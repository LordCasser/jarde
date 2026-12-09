//! `instanceof` type-pattern bindings through the public Engine
//! (`recover-proved-instanceof-bindings` 2.1). Sources in
//! `tests/fixtures/java17-instanceof-binding-source/`: `Bindings` (`length`, `twice`) and the renamed /
//! re-valued / side-effect-prefixed `Labels` (`sizeOf`) are the positives; `Patterns` keeps the
//! unadmitted shapes (`castOther`, `castSame`, `negated`, `shortCircuit`, and `sameType`, whose
//! `String` parameter has the same sequence of instruction offsets and opcodes as `length`,
//! but the pattern is unrepresentable in Java 17).
//!
//! Each debug leg (`javac --release 21 -g` and `-g:none`) is compiled once and presented under
//! `SourceTarget::JAVA_17` and `JAVA_8` with runtime release 21/8. Java 17 writes the binding
//! (`instanceof String <name>`) and uses it; every decoded instruction of the positive bodies —
//! the `instanceof`, the `checkcast`, the `astore` of the binding and the `ireturn` — appears in
//! the recovery source map bound to the method's physical identity. Java 8 writes ordinary
//! `instanceof`/cast without a binding. The unadmitted shapes never get a binding. Both targets'
//! emitted positives + the unchanged Driver recompile under their own `--release` and run under
//! `-Xverify:all` byte-identically to the original classes (null, hit, miss, two-path reads).

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use jarde_reader::classfile::{class_facts, method_code_facts};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::slice;

const BINDINGS: &str = include_str!("fixtures/java17-instanceof-binding-source/Bindings.java");
const LABELS: &str = include_str!("fixtures/java17-instanceof-binding-source/Labels.java");
const PATTERNS: &str = include_str!("fixtures/java17-instanceof-binding-source/Patterns.java");
const DRIVER: &str = include_str!("fixtures/java17-instanceof-binding-source/Driver.java");

const OP_IRETURN: u8 = 0xac;
const OP_CHECKCAST: u8 = 0xc0;
const OP_INSTANCEOF: u8 = 0xc1;

fn is_astore(opcode: u8) -> bool {
    (0x3a..=0x4e).contains(&opcode) && (opcode == 0x3a || (0x4b..=0x4e).contains(&opcode))
}

struct Original {
    bindings: Vec<u8>,
    labels: Vec<u8>,
    patterns: Vec<u8>,
    snapshot: ArtifactSnapshot,
    expected: String,
}

fn build(debug: bool, tag: &str) -> Original {
    let dir = ScratchDir::new(&format!("java17-instanceof-original-{tag}"));
    for (name, text) in [
        ("Bindings.java", BINDINGS),
        ("Labels.java", LABELS),
        ("Patterns.java", PATTERNS),
        ("Driver.java", DRIVER),
    ] {
        fs::write(dir.path().join(name), text).expect("source written");
    }
    let mut javac = Command::new(java_tool("javac"));
    javac.args(["--release", "21", if debug { "-g" } else { "-g:none" }]);
    let out = javac
        .arg("-d")
        .arg(dir.path())
        .arg(dir.path().join("Bindings.java"))
        .arg(dir.path().join("Labels.java"))
        .arg(dir.path().join("Patterns.java"))
        .arg(dir.path().join("Driver.java"))
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "javac --release 21 {} failed\n{}",
        if debug { "-g" } else { "-g:none" },
        String::from_utf8_lossy(&out.stderr)
    );
    let read = |class: &str| fs::read(dir.path().join(class)).expect("compiled class");
    let (bindings, labels, patterns) = (
        read("probe10/Bindings.class"),
        read("probe10/Labels.class"),
        read("probe10/Patterns.class"),
    );
    let snapshot = open_snapshot(store_jar(&[
        (b"probe10/Bindings.class".as_slice(), &bindings),
        (b"probe10/Labels.class".as_slice(), &labels),
        (b"probe10/Patterns.class".as_slice(), &patterns),
    ]));
    let expected = run(dir.path(), &[], "original");
    Original {
        bindings,
        labels,
        patterns,
        snapshot,
        expected,
    }
}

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
        .unwrap_or_else(|| panic!("scope: `{name}` does not close\n{class_text}"));
    lines[start..=end].join("\n")
}

/// The binding name of `instanceof String <name>` in `code`, when the text writes one.
/// The identifier bound by the first `instanceof String <name>` / `instanceof java.lang.String
/// <name>` in `code` (the ordinary form ends the test with `)`), or `None`.
fn binding_name(code: &str) -> Option<String> {
    const KEYWORDS: [&str; 2] = ["instanceof String", "instanceof java.lang.String"];
    let mut rest = code;
    loop {
        let next = KEYWORDS
            .iter()
            .filter_map(|keyword| rest.find(keyword).map(|at| (at, keyword.len())))
            .min_by_key(|(at, _)| *at);
        let (at, len) = next?;
        let after = rest[at + len..].trim_start();
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if !name.is_empty() {
            return Some(name);
        }
        rest = after;
    }
}

/// Every decoded `(bci, opcode)` of `class`'s method, from the same bytes through the reader.
fn instructions(bytes: &[u8], name: &str, descriptor: &str) -> Vec<(u32, u8)> {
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
    code.instructions
        .iter()
        .map(|i| (i.bci, i.opcode))
        .collect()
}

/// Positive contract on one method: binding written and used; the physical body really holds the
/// instanceof / checkcast / astore / ireturn shape; every instruction BCI is anchored by the
/// recovery source map bound to this method's identity.
fn assert_binding(report: &ClassSourceReport, bytes: &[u8], name: &str, descriptor: &str) {
    let text = block(&report.text, name);
    let code = common::non_comment_text(&text);
    let binding = binding_name(&code).unwrap_or_else(|| {
        panic!("projection: `{name}` writes no `instanceof String <name>`:\n{text}")
    });
    let uses = code.matches(&format!("{binding}.")).count();
    assert!(
        uses >= 1,
        "projection: `{name}` never reads the binding `{binding}`:\n{text}"
    );

    let ops = instructions(bytes, name, descriptor);
    for (what, pred) in [
        (
            "instanceof",
            (|op: u8| op == OP_INSTANCEOF) as fn(u8) -> bool,
        ),
        ("checkcast", (|op: u8| op == OP_CHECKCAST) as fn(u8) -> bool),
        ("astore", is_astore as fn(u8) -> bool),
        ("ireturn", (|op: u8| op == OP_IRETURN) as fn(u8) -> bool),
    ] {
        assert!(
            ops.iter().any(|(_, op)| pred(*op)),
            "physical shape: `{name}` has no {what}: {ops:?}"
        );
    }

    let member = report
        .methods
        .iter()
        .find(|m| {
            m.item.name.raw().0.as_slice() == name.as_bytes()
                && m.item.descriptor.raw().0.as_slice() == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("scope: no method {name}{descriptor}"));
    let ClassSourceOutcome::Recovered { report: run, .. } = &member.outcome else {
        panic!("scope: {name} must be recovered")
    };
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
        .filter(|(_, mine)| (bound && *mine) || !bound)
        .map(|(bci, _)| *bci)
        .collect();
    for (bci, opcode) in &ops {
        assert!(
            anchored.contains(bci),
            "source map: `{name}` BCI {bci} (opcode {opcode:#x}) has no origin bound to the method; anchored {anchored:?}"
        );
    }
}

/// A negative: no pattern binding, and the method is not silently emptied — either its ordinary
/// `instanceof` survives in the code, or the member carries the run's real fallback provenance
/// (`// @bytecode …` gaps / a `// jarde:` stop marker) with a recovered run behind it.
fn assert_no_binding(report: &ClassSourceReport, names: &[&str], target: SourceTarget) {
    let code = common::non_comment_text(&report.text);
    for name in names {
        let code_block = block(&code, name);
        assert!(
            binding_name(&code_block).is_none(),
            "{target:?}: `{name}` must not get a pattern binding:\n{code_block}"
        );
        let raw = block(&report.text, name);
        let ordinary = code_block.contains("instanceof");
        let fallback = raw.lines().any(|line| {
            line.trim_start().starts_with("// @bytecode")
                || line.trim_start().starts_with("// jarde: not recovered")
        });
        assert!(
            ordinary || fallback,
            "{target:?}: `{name}` must keep its ordinary instanceof or a real fallback marker:\n{raw}"
        );
        let member = report
            .methods
            .iter()
            .find(|m| m.item.name.raw().0.as_slice() == name.as_bytes())
            .unwrap_or_else(|| panic!("scope: no method {name}"));
        assert!(
            matches!(member.outcome, ClassSourceOutcome::Recovered { .. }),
            "{target:?}: `{name}` must still have its own recovery run: {:?}",
            member.outcome
        );
    }
}

fn run(dir: &Path, extra: &[&Path], stage: &str) -> String {
    let mut parts = vec![dir.to_path_buf()];
    parts.extend(extra.iter().map(|p| p.to_path_buf()));
    let classpath = std::env::join_paths(parts).expect("the class path joins");
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg("probe10.Driver")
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

/// Recompile the positive classes' emitted text under `release` beside the unchanged Driver and
/// run it; `Patterns` is the original class on the class path (not part of the claim).
fn assert_recompiles(original: &Original, target: SourceTarget) {
    let emitted = ScratchDir::new("java17-instanceof-emitted");
    let frozen = emitted.path().join("frozen");
    fs::create_dir_all(frozen.join("probe10")).unwrap();
    fs::write(frozen.join("probe10/Patterns.class"), &original.patterns).unwrap();
    let mut sources = Vec::new();
    for class in ["probe10/Bindings", "probe10/Labels"] {
        let report = present(&original.snapshot, class, target);
        let path = emitted.path().join(format!("{class}.java"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &report.text).unwrap();
        sources.push(path);
    }
    let driver = emitted.path().join("Driver.java");
    fs::write(&driver, DRIVER).unwrap();
    sources.push(driver);
    let out = Command::new(java_tool("javac"))
        .arg("--release")
        .arg(target.java_release().to_string())
        .arg("-g")
        .arg("-cp")
        .arg(&frozen)
        .arg("-d")
        .arg(emitted.path())
        .args(&sources)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "compile ({:?}): javac failed\n{}",
        target.java_release(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        run(emitted.path(), &[&frozen], "same output"),
        original.expected,
        "same output under target {}",
        target.java_release()
    );
}

fn exercise(debug: bool, tag: &str) {
    let original = build(debug, tag);
    let seventeen = present(
        &original.snapshot,
        "probe10/Bindings",
        SourceTarget::JAVA_17,
    );
    assert_binding(
        &seventeen,
        &original.bindings,
        "length",
        "(Ljava/lang/Object;)I",
    );
    assert_binding(
        &seventeen,
        &original.bindings,
        "twice",
        "(Ljava/lang/Object;)I",
    );
    let labels = present(&original.snapshot, "probe10/Labels", SourceTarget::JAVA_17);
    assert_binding(&labels, &original.labels, "sizeOf", "(Ljava/lang/Object;)I");
    let eight = present(&original.snapshot, "probe10/Bindings", SourceTarget::JAVA_8);
    assert_no_binding(&eight, &["length", "twice"], SourceTarget::JAVA_8);
    let eight_labels = present(&original.snapshot, "probe10/Labels", SourceTarget::JAVA_8);
    assert_no_binding(&eight_labels, &["sizeOf"], SourceTarget::JAVA_8);
    // Negatives, pinned on physical facts rather than source spelling: `split` really stores a
    // cast local (astore present) of a *different* parameter, `negated` really has the hit path
    // jump (`goto`) to a join, `widen` tests a supertype.
    let split = instructions(
        &original.patterns,
        "split",
        "(Ljava/lang/Object;Ljava/lang/Object;)I",
    );
    assert!(
        split.iter().any(|(_, op)| is_astore(*op)),
        "negative anchor: split stores its cast local: {split:?}"
    );
    let negated = instructions(&original.patterns, "negated", "(Ljava/lang/Object;)I");
    assert!(
        negated.iter().any(|(_, op)| *op == 0xa7),
        "negative anchor: negated has a goto: {negated:?}"
    );
    // Static-type boundary: `sameType` has the same sequence of instruction offsets and opcodes
    // as the `Object` positive `length` (instanceof / checkcast / astore on a `String` parameter),
    // yet `-source 17` rejects
    // `v instanceof String s`. Java 17 must keep the ordinary `instanceof` with no binding there.
    let same_type = instructions(&original.patterns, "sameType", "(Ljava/lang/String;)I");
    let positive = instructions(&original.bindings, "length", "(Ljava/lang/Object;)I");
    assert_eq!(
        same_type, positive,
        "sameType must have the same sequence of instruction offsets and opcodes as the Object positive"
    );
    for target in [SourceTarget::JAVA_17, SourceTarget::JAVA_8] {
        let patterns = present(&original.snapshot, "probe10/Patterns", target);
        assert_no_binding(
            &patterns,
            &[
                "castOther",
                "castSame",
                "sameType",
                "split",
                "widen",
                "negated",
                "shortCircuit",
            ],
            target,
        );
        let raw = block(&patterns.text, "sameType");
        let code = common::non_comment_text(&raw);
        let ordinary = ["instanceof String)", "instanceof java.lang.String)"]
            .iter()
            .any(|form| code.contains(form));
        let (cast, store) = (
            code.contains("(String)") || code.contains("(java.lang.String)"),
            code.contains("String ") && code.contains('='),
        );
        assert!(
            ordinary && cast && store,
            "{target:?}: `sameType` must keep its ordinary instanceof, cast and stored local:\n{raw}"
        );
    }
    assert_recompiles(&original, SourceTarget::JAVA_17);
    assert_recompiles(&original, SourceTarget::JAVA_8);
}

#[test]
fn bindings_recover_with_debug_info_and_behave_identically() {
    exercise(true, "g");
}

#[test]
fn bindings_recover_without_debug_info_and_behave_identically() {
    exercise(false, "gnone");
}
