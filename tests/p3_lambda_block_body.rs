//! A proved multi-statement lambda body is presented inside the block arrow at its use site
//! (`present-proved-java-structure` 5.2): the factory's arrow is a block carrying the donor's
//! ordered statements, the physical `lambda$…` helper keeps its method record, body and a marker,
//! the capture is still evaluated once at creation, and all of that is the same whether or not
//! `RuleDetails` is materialized. Each sample is compiled from source with `javac --release 8 -g`,
//! packaged as a plain JAR, presented by the public `Engine` for every source class (target and
//! SAM), recompiled together with the unchanged driver, and run under `-Xverify:all` against the
//! original classes' output.
//!
//! Sources: `tests/fixtures/p3-lambda-block-body/{base,variant}` — the pair the JADX 1.5.6 oracle
//! reproduced output-identically. The variant renames the class, method, locals and SAM parameter,
//! changes the constants, and adds two effective statements before the indy site so its BCI
//! differs. No assertion pins a javac-assigned helper index or BCI.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

struct Sample {
    package: &'static str,
    target: &'static str,
    sam: &'static str,
    factory: &'static str,
    /// The javac-chosen `lambda$<factory>$` prefix; the index after it is not pinned.
    donor_prefix: &'static str,
    sources: &'static [(&'static str, &'static str)],
    driver: (&'static str, &'static str),
    /// Tokens that physically live in the donor and nowhere else in the target class, in
    /// execution order. Spelling-independent: the recovery may rename locals, qualify names or
    /// rewrite `x++` as `x = x + 1`, so only literal fragments are matched.
    body_statements: &'static [&'static str],
    capture_marker: &'static str,
}

const BASE: Sample = Sample {
    package: "probe",
    target: "LambdaDonor",
    sam: "IntAction",
    factory: "build",
    donor_prefix: "lambda$build$",
    sources: &[
        (
            "probe/LambdaDonor.java",
            include_str!("fixtures/p3-lambda-block-body/base/probe/LambdaDonor.java"),
        ),
        (
            "probe/IntAction.java",
            include_str!("fixtures/p3-lambda-block-body/base/probe/IntAction.java"),
        ),
    ],
    driver: (
        "probe/Driver.java",
        include_str!("fixtures/p3-lambda-block-body/base/probe/Driver.java"),
    ),
    body_statements: &[
        "\"start:\"",
        "bodyCalls + 1",
        "IllegalStateException(\"negative:",
        "* 2",
        "\"end:\"",
    ],
    capture_marker: "[capture]",
};

const VARIANT: Sample = Sample {
    package: "probe2",
    target: "DonorProbe",
    sam: "Op",
    factory: "make",
    donor_prefix: "lambda$make$",
    sources: &[
        (
            "probe2/DonorProbe.java",
            include_str!("fixtures/p3-lambda-block-body/variant/probe2/DonorProbe.java"),
        ),
        (
            "probe2/Op.java",
            include_str!("fixtures/p3-lambda-block-body/variant/probe2/Op.java"),
        ),
    ],
    driver: (
        "probe2/Driver.java",
        include_str!("fixtures/p3-lambda-block-body/variant/probe2/Driver.java"),
    ),
    body_statements: &[
        "\"begin:\"",
        "runs + 1",
        "IllegalStateException(\"bad:",
        "* 7",
        "\"finish:\"",
    ],
    capture_marker: "[cap]",
};

impl Sample {
    fn internal(&self, simple: &str) -> String {
        format!("{}/{}", self.package, simple)
    }

    fn class_file(&self, source: &str) -> String {
        source.replace(".java", ".class")
    }
}

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are bounded")
}

fn run_driver(dir: &Path, sample: &Sample, stage: &str) -> String {
    let run = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg(format!("{}.Driver", sample.package))
        .output()
        .unwrap_or_else(|error| panic!("{stage}: JDK java starts: {error}"));
    assert!(
        run.status.success(),
        "{stage}: the program failed verification or execution\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout).to_string()
}

fn javac(dir: &Path, classpath: Option<&Path>, sources: &[PathBuf], stage: &str) {
    let mut command = Command::new(java_tool("javac"));
    command.args(["--release", "8", "-g"]);
    if let Some(classpath) = classpath {
        command.arg("-cp").arg(classpath);
    }
    command.arg("-d").arg(dir);
    for source in sources {
        command.arg(source);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{stage}: JDK javac starts: {error}"));
    assert!(
        output.status.success(),
        "{stage}: javac --release 8 rejected the sources\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Compile and run the untouched sources: the behaviour every later leg must reproduce.
fn original_output(dir: &Path, sample: &Sample) -> String {
    let mut sources: Vec<PathBuf> = Vec::new();
    for (path, content) in sample.sources.iter().copied().chain([sample.driver]) {
        let file = dir.join(path);
        fs::create_dir_all(file.parent().expect("the source has a parent"))
            .expect("the source directory is created");
        fs::write(&file, content).expect("the fixture source is written");
        sources.push(file);
    }
    // Explicit `-g` (full `LocalVariableTable`), as the recorded JADX oracle was built: without
    // it javac emits `-g:source,lines` only and JADX 1.5.6 renders this donor uncompilable.
    javac(dir, None, &sources, "original");
    let output = run_driver(dir, sample, "original");
    assert!(
        output.ends_with("OK\n") && output.contains(sample.capture_marker),
        "original: the driver's own assertions did not pass\n{output}"
    );
    output
}

/// The target classes as the entries of a plain JAR (a closed load domain).
fn target_jar(dir: &Path, sample: &Sample) -> Vec<u8> {
    let names: Vec<Vec<u8>> = sample
        .sources
        .iter()
        .map(|(path, _)| sample.class_file(path).into_bytes())
        .collect();
    let bodies: Vec<Vec<u8>> = names
        .iter()
        .map(|name| {
            fs::read(dir.join(String::from_utf8_lossy(name).as_ref()))
                .expect("the original class is read")
        })
        .collect();
    let entries: Vec<(&[u8], &[u8])> = names
        .iter()
        .map(Vec::as_slice)
        .zip(bodies.iter().map(Vec::as_slice))
        .collect();
    store_jar(&entries)
}

/// Both evidence selections: the ordinary request, and the same request plus `RuleDetails`.
fn evidence_selections() -> Vec<(&'static str, RecoveryEvidenceRequest)> {
    vec![
        ("essential", RecoveryEvidenceRequest::essential()),
        (
            "RuleDetails",
            RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::RuleDetails),
        ),
    ]
}

fn class_source(
    snapshot: &ArtifactSnapshot,
    internal: &str,
    evidence: &RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let request = class_source_request(snapshot, internal, EnvironmentPolicy::PlainJar);
    match Engine::new()
        .class_source_with_evidence(slice::from_ref(snapshot), &request, evidence, &mut budget())
        .unwrap_or_else(|error| panic!("scope: {internal} request fails: {error:?}"))
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => {
            panic!("scope: {internal} is ambiguous: {candidates:?}")
        }
        OperationOutcome::Incomplete(reason) => {
            panic!("scope: {internal} is incomplete: {reason:?}")
        }
    }
}

fn spelling(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn method<'a>(
    report: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0.as_slice() == name.as_bytes() && method.item.descriptor.raw().0.as_slice() == descriptor.as_bytes()
        })
        .unwrap_or_else(|| {
            let present: Vec<String> = report
                .methods
                .iter()
                .map(|method| format!("{}{}", spelling(method.item.name.raw().0.as_slice()), spelling(method.item.descriptor.raw().0.as_slice())))
                .collect();
            panic!("scope: no method {name}{descriptor} in the presented class; present: {present:?}\n{}", report.text)
        })
}

/// The member block of the assembled class text whose declaration line contains `declared`
/// (e.g. ` build(`): its `//` marker lines, the declaration, and the body up to the one-level
/// closing brace.
fn block_declared(class_text: &str, declared: &str, what: &str) -> String {
    let lines: Vec<&str> = class_text.lines().collect();
    let mut start = lines
        .iter()
        .position(|line| {
            line.ends_with('{') && line.contains(declared) && !line.trim_start().starts_with("//")
        })
        .unwrap_or_else(|| {
            panic!("alias: no declaration line containing `{declared}` ({what})\n{class_text}")
        });
    while start > 0 && lines[start - 1].trim_start().starts_with("//") {
        start -= 1;
    }
    block_from(&lines, start, class_text, what)
}

/// The member block holding the **last** occurrence of `token` (a body inlined into the factory
/// repeats the donor's statements earlier in the class): the member declaration above it.
fn block_with_body(class_text: &str, token: &str, what: &str) -> String {
    let position = class_text.rfind(token).unwrap_or_else(|| {
        panic!("alias: no assembled member body contains `{token}` ({what})\n{class_text}")
    });
    let before = &class_text[..position];
    let lines: Vec<&str> = class_text.lines().collect();
    let mut start = before
        .lines()
        .rev()
        .position(|line| {
            line.starts_with("    ") && !line.starts_with("     ") && line.ends_with('{')
        })
        .map(|from_end| before.lines().count() - from_end - 1)
        .unwrap_or_else(|| {
            panic!("alias: no member declaration above the body of {what}\n{class_text}")
        });
    while start > 0 && lines[start - 1].trim_start().starts_with("//") {
        start -= 1;
    }
    block_from(&lines, start, class_text, what)
}

fn block_from(lines: &[&str], start: usize, class_text: &str, what: &str) -> String {
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| **line == "    }")
        .map(|(index, _)| index)
        .unwrap_or_else(|| {
            panic!("alias: the block of {what} does not close at member depth\n{class_text}")
        });
    lines[start..=end].join("\n")
}

/// The identifier the block's declaration line names, before its parameter list.
fn name_of(block: &str) -> String {
    let declaration = block
        .lines()
        .find(|line| !line.trim_start().starts_with("//"))
        .expect("a block has a declaration");
    let open = declaration
        .find('(')
        .expect("a member declaration has a parameter list");
    let name: String = declaration[..open]
        .chars()
        .rev()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '$')
        .collect();
    name.chars().rev().collect()
}

/// Scope, from the physical reports only: the class declared itself, and the factory and the
/// synthetic donor keep their method-table name, descriptor, identity and flag, the donor's own
/// run being reported. What the assembled source writes is checked on `report.text`.
fn assert_scope(report: &ClassSourceReport, sample: &Sample) {
    assert!(
        report.declaration.is_some(),
        "scope: the class declaration was refused\n{}",
        report.text
    );
    let _ = method(
        report,
        sample.factory,
        &format!("(I)L{};", sample.internal(sample.sam)),
    );
    let donors: Vec<&ClassSourceMethod> = report
        .methods
        .iter()
        .filter(|method| {
            method
                .item
                .name
                .raw()
                .0
                .as_slice()
                .starts_with(sample.donor_prefix.as_bytes())
                && method.item.descriptor.raw().0.as_slice() == b"(II)I"
        })
        .collect();
    assert_eq!(
        donors.len(),
        1,
        "scope: exactly one `(II)I` donor named `{}`… must remain in the method table, found {}\n{}",
        sample.donor_prefix,
        donors.len(),
        report.text
    );
    let donor = donors[0];
    assert_eq!(
        (
            donor.item.identity.name.0.as_slice(),
            donor.item.identity.descriptor.0.as_slice()
        ),
        (donor.item.name.raw().0.as_slice(), b"(II)I".as_slice()),
        "scope: the donor's physical identity is its method-table name and descriptor"
    );
    assert_ne!(
        donor.item.access_flags & 0x1000,
        0,
        "scope: the donor is still reported as synthetic"
    );
    assert!(
        matches!(donor.outcome, ClassSourceOutcome::Recovered { .. }),
        "scope: the donor's own body run must be reported, got {:?}",
        donor.outcome
    );
}

/// The exact marker the retained helper carries once its body is presented in the arrow.
const PRESENTED_MARKER: &str = "body also presented at the lambda use site";

/// Capture/block, on the assembled class text: the factory block carries a block arrow holding
/// the donor's tokens in order, nothing from the body precedes the arrow (the creation site),
/// the factory no longer forwards to the helper, and the retained helper is declared under an
/// alias of the donor's raw name (the factory's own lambda would collide with the raw name),
/// keeps the body and the marker.
fn assert_block_body(report: &ClassSourceReport, sample: &Sample) {
    let factory_block = block_declared(
        &report.text,
        &format!(" {}(", sample.factory),
        "the factory",
    );
    let arrow = factory_block.find("-> {").unwrap_or_else(|| {
        panic!("capture: `{}` must present the proved body as a block arrow, found a forwarding or expression arrow:\n{factory_block}", sample.factory)
    });
    let mut previous = arrow;
    for statement in sample.body_statements {
        let position = factory_block[previous..].find(statement).unwrap_or_else(|| {
            panic!("capture: the block arrow of `{}` must carry `{statement}` after the statements before it:\n{factory_block}", sample.factory)
        }) + previous;
        previous = position + statement.len();
    }
    for statement in sample.body_statements {
        assert!(
            !factory_block[..arrow].contains(statement),
            "capture: `{statement}` must not be emitted before the arrow (the creation site):\n{factory_block}"
        );
    }
    let helper_block = block_with_body(
        &report.text,
        sample.body_statements[sample.body_statements.len() - 1],
        "the retained helper",
    );
    let alias = name_of(&helper_block);
    // The donor's raw name is read from its physical identity; the source declares it under
    // another name (the established `<raw>$jarde` alias still starts with `lambda$`, so the
    // check is inequality with the raw name, not a prefix rule).
    let donor = report
        .methods
        .iter()
        .find(|method| {
            method
                .item
                .name
                .raw()
                .0
                .as_slice()
                .starts_with(sample.donor_prefix.as_bytes())
                && method.item.descriptor.raw().0.as_slice() == b"(II)I"
        })
        .expect("scope: the donor's physical record (assert_scope checked it)");
    let raw_name = spelling(donor.item.identity.name.0.as_slice());
    assert_ne!(
        alias, raw_name,
        "alias: the retained helper is declared under the donor's raw name `{raw_name}`, which the lambda in `{}` re-synthesizes:\n{helper_block}",
        sample.factory
    );
    assert!(
        !factory_block.contains(&format!("{alias}(")),
        "capture: `{}` must not forward to the helper `{alias}` once the body is presented:\n{factory_block}",
        sample.factory
    );
    for statement in sample.body_statements {
        assert!(
            helper_block.contains(statement),
            "alias: the retained helper `{alias}` must keep `{statement}`:\n{helper_block}"
        );
    }
    assert!(
        helper_block.contains(PRESENTED_MARKER),
        "marker: the retained helper `{alias}` must carry `{PRESENTED_MARKER}`:\n{helper_block}"
    );
}

/// RuleDetails independence: both selections write the same class text and publish the same
/// physical reports (identity, raw name, descriptor, flags).
fn assert_same_text(a: &ClassSourceReport, b: &ClassSourceReport, internal: &str) {
    assert_eq!(
        a.text, b.text,
        "RuleDetails independence: {internal} text differs between the two evidence selections"
    );
    let physical = |report: &ClassSourceReport| {
        report
            .methods
            .iter()
            .map(|method| {
                (
                    format!("{:?}", method.item.identity),
                    method.item.name.raw().0.clone(),
                    method.item.descriptor.raw().0.clone(),
                    method.item.access_flags,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        physical(a),
        physical(b),
        "RuleDetails independence: {internal} physical reports differ between the two evidence selections"
    );
}

fn exercise(dir_tag: &str, sample: &Sample) {
    let original = ScratchDir::new(&format!("p3-lambda-block-body-{dir_tag}-original"));
    let expected = original_output(original.path(), sample);

    let snapshot = open_snapshot(target_jar(original.path(), sample));
    let emitted = ScratchDir::new(&format!("p3-lambda-block-body-{dir_tag}-jarde"));
    let mut selections: Vec<(&'static str, Vec<ClassSourceReport>)> = Vec::new();
    for (selection, evidence) in evidence_selections() {
        let mut reports = Vec::new();
        for (path, _) in sample.sources {
            let report = class_source(&snapshot, &path.replace(".java", ""), &evidence);
            let out = emitted.path().join(selection).join(path);
            fs::create_dir_all(out.parent().expect("the emitted source has a parent"))
                .expect("the emitted directory is created");
            fs::write(&out, &report.text).expect("the recovered source is written");
            reports.push(report);
        }
        selections.push((selection, reports));
    }
    for (((path, _), a), b) in sample
        .sources
        .iter()
        .zip(&selections[0].1)
        .zip(&selections[1].1)
    {
        assert_same_text(a, b, &path.replace(".java", ""));
    }
    let target_report = &selections[0].1[0];
    assert_scope(target_report, sample);
    assert_block_body(target_report, sample);

    for (selection, _) in &selections {
        let out = emitted.path().join(selection);
        let driver = out.join(sample.driver.0);
        fs::write(&driver, sample.driver.1).expect("the driver source is written");
        let mut sources: Vec<PathBuf> = sample
            .sources
            .iter()
            .map(|(path, _)| out.join(path))
            .collect();
        sources.push(driver);
        javac(&out, None, &sources, &format!("compile ({selection})"));
        let actual = run_driver(&out, sample, &format!("same output ({selection})"));
        assert_eq!(
            actual, expected,
            "same output ({selection}): the recompiled {} must behave exactly as the original class",
            sample.target
        );
    }
}

#[test]
fn proved_multi_statement_body_is_presented_in_the_block_arrow_base() {
    exercise("base", &BASE);
}

#[test]
fn proved_multi_statement_body_is_presented_in_the_block_arrow_variant() {
    exercise("variant", &VARIANT);
}

/// Three-way record (original / JADX / Jarde) for anyone with JADX installed. Ordinary
/// `cargo test` never needs JADX: this test is `#[ignore]`d and runs only when asked
/// (`JARDE_TEST_JADX` or `jadx` on PATH).
#[test]
#[ignore = "needs JADX (1.5.6) on PATH or JARDE_TEST_JADX"]
fn jadx_three_way_oracle_matches_original_output() {
    let jadx = std::env::var_os("JARDE_TEST_JADX")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("jadx"));
    let version = Command::new(&jadx)
        .arg("--version")
        .output()
        .expect("jadx starts");
    assert!(
        version.status.success(),
        "jadx --version failed: {}",
        String::from_utf8_lossy(&version.stderr)
    );
    let version = String::from_utf8_lossy(&version.stdout).trim().to_string();
    assert!(
        version.contains("1.5.6"),
        "this oracle was recorded with JADX 1.5.6, found {version}"
    );
    eprintln!("jadx version: {version}");

    for (tag, sample) in [("base", &BASE), ("variant", &VARIANT)] {
        let work = ScratchDir::new(&format!("p3-lambda-block-body-{tag}-jadx"));
        let expected = original_output(work.path(), sample);
        let jar = work.path().join("target.jar");
        fs::write(&jar, target_jar(work.path(), sample)).expect("the target jar is written");
        let decompiled = work.path().join("jadx");
        let decompile = Command::new(&jadx)
            .arg("-d")
            .arg(&decompiled)
            .arg(&jar)
            .output()
            .expect("jadx starts");
        assert!(
            decompile.status.success(),
            "jadx failed:\n{}",
            String::from_utf8_lossy(&decompile.stderr)
        );
        let classes = work.path().join("jadx-classes");
        fs::create_dir_all(&classes).expect("the classes directory is created");
        let sources: Vec<PathBuf> = sample
            .sources
            .iter()
            .map(|(path, _)| decompiled.join("sources").join(path))
            .collect();
        javac(&classes, None, &sources, "compile (jadx)");
        let driver = work.path().join("driver").join(sample.driver.0);
        fs::create_dir_all(driver.parent().expect("driver parent"))
            .expect("the driver directory is created");
        fs::write(&driver, sample.driver.1).expect("the driver source is written");
        javac(
            &classes,
            Some(&classes),
            std::slice::from_ref(&driver),
            "compile (jadx, driver)",
        );
        let actual = run_driver(&classes, sample, "same output (jadx)");
        assert_eq!(
            actual, expected,
            "same output (jadx): the recompiled {} must behave exactly as the original class",
            sample.target
        );
    }
}
