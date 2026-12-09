//! `recover-twr-javac8-close-sequence`: the JDK 8 `try`-with-resources closing sequence — a blank
//! primary copy (`aconst_null; astore p`), the rethrow relay the body's own row runs through, and
//! every close guarded twice — recovers as the source `try (T n = …) { … }`, while the newer
//! lowering's resource statements and every weakened geometry of the older one keep the answers
//! they had. Direct field concatenations in `use` and `close` recover independently.
//!
//! The two legs are the patrol's own frozen fixtures (one `TR.java`, compiled by Corretto 1.8.0_432
//! and by javac 23 `--release 8`):
//! `openspec/evidence/java-syntax-2026-10-04/twr-javac8-codegen-patrol/fixture/`.

mod common;

use common::{ScratchDir, class_source_request, java_tool};
use jarde::*;
use std::{env, fs, path::Path, process::Command, slice};

const REAL_JAVAC8: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-04/twr-javac8-codegen-patrol/fixture/real-javac8-TR/TR.class"
);
const JAVAC23: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-04/twr-javac8-codegen-patrol/fixture/javac23-TR/TR.class"
);
/// The pre-change presentation of the javac 23 leg, frozen before this slice was written
/// (`class-source --format text`, content and bookkeeping planes in one document).
const JAVAC23_RENDERED: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-04/twr-javac8-codegen-patrol/results/TR-javac23-rendered.txt"
);

fn limits() -> Limits {
    Limits {
        input_bytes: 1 << 20,
        archive_entries: 1_000,
        entry_bytes: 1 << 20,
        read_bytes: 1 << 20,
        class_bytes: 1 << 20,
        attribute_bytes: 1 << 20,
        code_bytes: 1 << 20,
        result_items: 1 << 20,
        output_bytes: 1 << 20,
        class_headers: 10,
        method_bodies: 10,
        ir_items: 1 << 20,
        ir_edges: 1 << 20,
        analysis_steps: 1 << 20,
        normalization_clones: 1 << 20,
        nested_depth: 8,
        dependency_depth: 4,
        elapsed_millis: u64::MAX,
    }
}

fn class_source(bytes: &[u8]) -> ClassSourceReport {
    class_source_with_header_cap(bytes, 10)
}

fn class_source_with_header_cap(bytes: &[u8], header_cap: u64) -> ClassSourceReport {
    match class_source_outcome_with_header_cap(bytes, header_cap) {
        OperationOutcome::Performed(report) => report,
        other => panic!("an ample class-source request completes: {other:?}"),
    }
}

fn class_source_outcome_with_header_cap(
    bytes: &[u8],
    header_cap: u64,
) -> OperationOutcome<ClassSourceReport> {
    let engine = Engine::new();
    let mut bounded = limits();
    bounded.class_headers = header_cap;
    let mut budget = Budget::new(bounded);
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("a standalone class fixture opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("TR"),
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
    engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("a legal class-source request is answered")
}

fn member<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("no method `{name}` in the fixture"))
}

/// The member's own text, as the assembled source writes it.
fn method_text<'a>(report: &'a ClassSourceReport, name: &str) -> &'a str {
    member(report, name).text.as_str()
}

/// Whether the member still carries the presentation's "not recovered" marker.
fn is_refused(report: &ClassSourceReport, name: &str) -> bool {
    method_text(report, name).contains("// jarde: not recovered:")
}

#[test]
fn the_older_lowerings_level_is_recovered_as_a_try_with_resources() {
    let report = class_source(REAL_JAVAC8);
    let one = method_text(&report, "one");
    assert!(
        !is_refused(&report, "one"),
        "the JDK 8 closing sequence recovers: {one}"
    );
    assert!(
        one.contains("try (TR local1 = new TR(arg0)) {"),
        "the header declares the resource the compiler filled:\n{one}"
    );
    assert!(
        one.contains("return local3;"),
        "the body's own return stays inside the braces:\n{one}"
    );
    // The compiler's own machinery — the blank primary copy, the relay, the double guards, the
    // suppression — is what the header and the braces replaced: none of it is source text.
    for absent in [
        "aconst_null",
        "addSuppressed",
        "ifnull",
        "athrow",
        "primar",
        "@bytecode",
    ] {
        assert!(
            !one.contains(absent),
            "the presentation states no `{absent}`:\n{one}"
        );
    }
    // The double-resource statement of the same fixture is outside this slice: it keeps the
    // refusal it had (the patrol's own MVP boundary).
    assert!(
        is_refused(&report, "two"),
        "the two-resource statement keeps its refusal:\n{}",
        method_text(&report, "two")
    );
}

#[test]
fn the_newer_lowerings_keep_their_resource_text_with_recovered_field_concats() {
    // Compare a completed source unit; the shared preparation also fits the original cap=10.
    let report = class_source_with_header_cap(JAVAC23, task_limits(&[]).unwrap().class_headers);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let rendered = report.text.as_bytes();
    // Keep the historical snapshot intact. Only the two independently proved field chains
    // change; every other byte, including the complete one/two resource statements, must match.
    let expected = std::str::from_utf8(JAVAC23_RENDERED)
        .expect("the frozen presentation is UTF-8")
        .replacen(
            "return new java.lang.StringBuilder().append(\"used:\").append(this.name).toString();",
            "return \"used:\" + this.name;",
            1,
        )
        .replacen(
            "java.lang.System.out.println((java.lang.String) new java.lang.StringBuilder().append(\"closed:\").append(this.name).toString());",
            "java.lang.System.out.println(\"closed:\" + this.name);",
            1,
        );
    assert!(
        expected.as_bytes().starts_with(rendered),
        "the javac 23 leg changed beyond its two recovered field chains:\n{}",
        report.text
    );
}

#[test]
#[ignore = "requires JAVA8_HOME and JDK 23 (JARDE_TEST_JAVA_HOME, JAVA_HOME, or PATH)"]
fn single_resource_class_round_trips_with_both_jdks() {
    // This source variant of the patrol fixture limits the input class to one resource.
    let source = include_str!("fixtures/p3-twr-lead-sequence/single-resource/TR.java");
    let java8_home = env::var_os("JAVA8_HOME").expect("set JAVA8_HOME to a native JDK 8 home");
    let java8_bin = Path::new(&java8_home).join("bin");
    let expected = b"closed:p\nused:p\n";
    for (leg, javac, java, flags, version_prefix) in [
        (
            "native javac 8",
            java8_bin.join("javac"),
            java8_bin.join("java"),
            &[][..],
            "1.8",
        ),
        (
            "javac 23 --release 8",
            java_tool("javac"),
            java_tool("java"),
            &["--release", "8"][..],
            "23",
        ),
    ] {
        let version = Command::new(&javac)
            .arg("-version")
            .output()
            .unwrap_or_else(|error| panic!("{leg}: javac -version starts: {error}"));
        // JDK 8 reports the version on stderr, while JDK 23 reports it on stdout.
        let version_text = format!(
            "{}{}",
            String::from_utf8_lossy(&version.stdout),
            String::from_utf8_lossy(&version.stderr)
        );
        let expected_version = format!("javac {version_prefix}");
        assert!(
            version.status.success()
                && matches!(version_text.trim().strip_prefix(&expected_version), Some(suffix) if suffix.is_empty() || suffix.starts_with('.')),
            "{leg}: unexpected javac version from {}: {version_text}",
            javac.display()
        );

        let original = ScratchDir::new("twr-single-resource-original");
        let recovered = ScratchDir::new("twr-single-resource-recovered");
        compile_round_trip_source(&javac, flags, original.path(), source, leg, "original");

        let engine = Engine::new();
        let mut budget = Budget::new(limits());
        let bytes = fs::read(original.path().join("TR.class")).expect("read original TR.class");
        let snapshot = engine
            .open(ArtifactInput::bytes(bytes), &mut budget)
            .unwrap_or_else(|error| panic!("{leg}: original class opens: {error}"));
        let request = class_source_request(&snapshot, "TR", EnvironmentPolicy::SingleClass);
        let report = match engine
            .class_source(slice::from_ref(&snapshot), &request, &mut budget)
            .unwrap_or_else(|error| panic!("{leg}: class source request succeeds: {error}"))
        {
            OperationOutcome::Performed(report) => report,
            other => panic!("{leg}: expected a class source report, got {other:?}"),
        };
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. })
                && report.text.contains("try (TR ")
                && !report.text.contains("// jarde: not recovered:"),
            "{leg}: expected complete single-resource recovery ({:?}):\n{}",
            report.execution,
            report.text
        );
        compile_round_trip_source(
            &javac,
            flags,
            recovered.path(),
            &report.text,
            leg,
            "recovered",
        );

        let original_stdout = run_round_trip_class(&java, original.path(), leg, "original");
        let recovered_stdout = run_round_trip_class(&java, recovered.path(), leg, "recovered");
        assert_eq!(original_stdout, expected, "{leg}: original stdout");
        assert_eq!(recovered_stdout, original_stdout, "{leg}: recovered stdout");
    }
}

fn compile_round_trip_source(
    javac: &Path,
    flags: &[&str],
    dir: &Path,
    source: &str,
    leg: &str,
    stage: &str,
) {
    fs::write(dir.join("TR.java"), source).expect("write the complete TR.java");
    let output = Command::new(javac)
        .current_dir(dir)
        .args(flags)
        .args(["-classpath", ".", "-d", ".", "TR.java"])
        .output()
        .unwrap_or_else(|error| panic!("{leg}: {stage} javac starts: {error}"));
    assert!(
        output.status.success(),
        "{leg}: {stage} javac exited with {}:\n{}\nComplete source:\n{source}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_round_trip_class(java: &Path, dir: &Path, leg: &str, stage: &str) -> Vec<u8> {
    let output = Command::new(java)
        .current_dir(dir)
        .args(["-Xverify:all", "-cp", ".", "TR"])
        .output()
        .unwrap_or_else(|error| panic!("{leg}: {stage} java starts: {error}"));
    assert!(
        output.status.success(),
        "{leg}: {stage} java exited with {}:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn a_weakened_geometry_keeps_the_refusal() {
    // Each probe weakens exactly one of the facts the older lowering's proof reads, on the frozen
    // fixture itself: the body's catch-all row (the row that carries the relay's rethrow into the
    // close handler), and the suppression chain's head (the handler that rethrow reaches).
    type WeakenedProbe<'a> = (&'a str, fn(Vec<u8>) -> Vec<u8>);
    let weakened: [WeakenedProbe<'_>; 2] = [
        ("body catch-all row typed", |bytes| {
            patch_row(&bytes, 2, |row| {
                row[6..8].copy_from_slice(&15u16.to_be_bytes())
            })
        }),
        ("suppression chain head cut", |bytes| {
            patch_row(&bytes, 4, |row| {
                row[4..6].copy_from_slice(&85u16.to_be_bytes())
            })
        }),
    ];
    for (name, weaken) in weakened {
        let report = class_source(&weaken(REAL_JAVAC8.to_vec()));
        assert!(
            is_refused(&report, "one"),
            "{name}: the weakened geometry stays refused:\n{}",
            method_text(&report, "one")
        );
    }
}

#[test]
fn swapped_close_guard_targets_keep_the_refusal() {
    // The two `ifnull`s of the normal path's close group, with their targets exchanged: the
    // resource's guard jumps to the plain close and the lead's guard to the exit, so neither arm
    // rejoins the exit the proof read.
    let bytes = swap_guard_targets(REAL_JAVAC8, 17, 21, 46, 42);
    let report = class_source(&bytes);
    assert!(
        is_refused(&report, "one"),
        "the swapped guard targets stay refused:\n{}",
        method_text(&report, "one")
    );
}

#[test]
fn older_lowering_requires_full_exception_coverage() {
    let control = class_source(REAL_JAVAC8);
    assert!(!is_refused(&control, "one"));
    assert!(method_text(&control, "one").contains("try (TR "));

    let layout = one_code(REAL_JAVAC8);
    let rows: Vec<_> = REAL_JAVAC8[layout.table..]
        .as_chunks::<8>()
        .0
        .iter()
        .take(u2(REAL_JAVAC8, layout.table - 2) as usize)
        .map(|row| (u2(row, 0), u2(row, 2), u2(row, 4), u2(row, 6)))
        .collect();
    let [(relay, close_entry)] = rows
        .windows(2)
        .enumerate()
        .filter_map(|(ordinal, pair)| {
            let (start, end, _, catch) = pair[0];
            let (next_start, next_end, handler, next_catch) = pair[1];
            (layout.throwable_classes.contains(&catch)
                && next_catch == 0
                && (start, end) == (next_start, next_end))
                .then_some((ordinal, handler))
        })
        .collect::<Vec<_>>()[..]
    else {
        panic!("one typed relay immediately precedes its same-range catch-all");
    };
    let [exceptional_guard] = rows
        .iter()
        .enumerate()
        .filter_map(|(ordinal, &(start, _, _, catch))| {
            (start >= close_entry && layout.throwable_classes.contains(&catch)).then_some(ordinal)
        })
        .collect::<Vec<_>>()[..]
    else {
        panic!("one suppression guard protects the close in the catch-all handler");
    };

    // Exception leaves the body uncovered for AssertionError; Error leaves the close uncovered
    // for RuntimeException. Append one type to the constant pool while preserving all existing
    // indices and stack map frames.
    let count = u2(REAL_JAVAC8, 8);
    for (label, ordinal, catch_name) in [
        ("relay", relay, "java/lang/Exception"),
        (
            "exceptional close guard",
            exceptional_guard,
            "java/lang/Error",
        ),
    ] {
        let mut narrowed = patch_row(REAL_JAVAC8, ordinal, |row| {
            row[6..8].copy_from_slice(&(count + 1).to_be_bytes());
        });
        let mut entries = vec![1];
        entries.extend((catch_name.len() as u16).to_be_bytes());
        entries.extend(catch_name.bytes());
        entries.push(7);
        entries.extend(count.to_be_bytes());
        narrowed.splice(layout.pool_end..layout.pool_end, entries);
        narrowed[8..10].copy_from_slice(&(count + 2).to_be_bytes());

        let report = class_source(&narrowed);
        let one = member(&report, "one");
        let ClassSourceOutcome::Recovered { report: run, .. } = &one.outcome else {
            panic!(
                "{label}: expected a completed recovery report for one: {:?}",
                one.outcome
            );
        };
        assert_eq!(run.quality, Quality::Fallback, "{label}");
        assert_eq!(run.content, RecoveryContent::ExplanationOnly, "{label}");
        assert!(is_refused(&report, "one"), "{label}: expected refusal");
        assert!(
            !run.regions.iter().any(|region| {
                region.structured && region.rule.is_some_and(|rule| rule.rule() == "twr")
            }),
            "{label}: no structured TWR region is admitted"
        );
        assert!(!one.text.contains("try (TR "), "{label}: no try is emitted");
    }

    // A catch-all on the exceptional close guard retains the legal proof and structured TWR.
    let catch_all_guard = patch_row(REAL_JAVAC8, exceptional_guard, |row| {
        row[6..8].copy_from_slice(&0u16.to_be_bytes());
    });
    let report = class_source(&catch_all_guard);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let one = member(&report, "one");
    let ClassSourceOutcome::Recovered { report: run, .. } = &one.outcome else {
        panic!(
            "expected a completed recovery report for one: {:?}",
            one.outcome
        );
    };
    assert!(matches!(run.execution, ExecutionReport::Complete { .. }));
    assert_eq!(run.quality, Quality::Structured);
    assert!(run.fallbacks.is_empty());
    assert!(!is_refused(&report, "one"));
    assert!(run.regions.iter().any(|region| {
        region.structured && region.rule.is_some_and(|rule| rule.rule() == "twr")
    }));
    assert!(
        one.text.contains("try (TR "),
        "the catch-all guard retains TWR:\n{}",
        one.text
    );
}

/// One exception-table row of `TR.one()`'s `Code` attribute, patched in place.
fn patch_row(bytes: &[u8], ordinal: usize, patch: impl FnOnce(&mut [u8; 8])) -> Vec<u8> {
    let table = one_code(bytes).table;
    let mut row = [0u8; 8];
    row.copy_from_slice(&bytes[table + ordinal * 8..table + ordinal * 8 + 8]);
    patch(&mut row);
    let mut patched = bytes.to_vec();
    patched[table + ordinal * 8..table + ordinal * 8 + 8].copy_from_slice(&row);
    patched
}

/// The two branch instructions' 16-bit operands exchanged, in `TR.one()`'s code: `first` and
/// `second` are the branch BCIs, `first_target` and `second_target` the BCIs they currently reach.
fn swap_guard_targets(
    bytes: &[u8],
    first: u32,
    second: u32,
    first_target: u32,
    second_target: u32,
) -> Vec<u8> {
    let code = one_code(bytes).code;
    let mut patched = bytes.to_vec();
    for (at, target) in [(first, second_target), (second, first_target)] {
        let offset = i64::from(target) - i64::from(at);
        let offset = i16::try_from(offset).expect("a branch target within one method");
        let at = code + at as usize + 1;
        patched[at..at + 2].copy_from_slice(&offset.to_be_bytes());
    }
    patched
}

struct OneCode {
    code: usize,
    table: usize,
    pool_end: usize,
    throwable_classes: Vec<u16>,
}

fn u2(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

/// The file offsets and constant-pool entries used to construct mutations of `TR.one()`.
fn one_code(bytes: &[u8]) -> OneCode {
    fn u4(bytes: &[u8], at: usize) -> usize {
        u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
    }
    let mut at = 8;
    let cp_count = u2(bytes, at);
    at += 2;
    let mut utf8 = vec![None; cp_count as usize];
    let mut classes = Vec::new();
    let mut index = 1;
    while index < cp_count {
        let tag = bytes[at];
        at += 1;
        match tag {
            1 => {
                let length = u2(bytes, at) as usize;
                at += 2;
                utf8[index as usize] =
                    Some(String::from_utf8_lossy(&bytes[at..at + length]).into_owned());
                at += length;
            }
            3 | 4 => at += 4,
            5 | 6 => {
                at += 8;
                index += 1;
            }
            7 => {
                classes.push((index, u2(bytes, at)));
                at += 2;
            }
            8 | 16 | 19 | 20 => at += 2,
            9 | 10 | 11 | 12 | 17 | 18 => at += 4,
            15 => at += 3,
            tag => panic!("known constant-pool tag {tag}"),
        }
        index += 1;
    }
    let pool_end = at;
    at += 6;
    let interfaces = u2(bytes, at);
    at += 2 + 2 * interfaces as usize;
    let skip_member = |at: &mut usize| {
        let attributes = u2(bytes, *at + 6);
        *at += 8;
        for _ in 0..attributes {
            *at += 6 + u4(bytes, *at + 2);
        }
    };
    let fields = u2(bytes, at);
    at += 2;
    for _ in 0..fields {
        skip_member(&mut at);
    }
    let methods = u2(bytes, at);
    at += 2;
    for _ in 0..methods {
        let name = utf8[u2(bytes, at + 2) as usize].clone();
        let descriptor = utf8[u2(bytes, at + 4) as usize].clone();
        let attributes = u2(bytes, at + 6);
        at += 8;
        for _ in 0..attributes {
            let attribute = utf8[u2(bytes, at) as usize].clone();
            let length = u4(bytes, at + 2);
            let body = at + 6;
            if name.as_deref() == Some("one")
                && descriptor.as_deref() == Some("(Ljava/lang/String;)Ljava/lang/String;")
                && attribute.as_deref() == Some("Code")
            {
                let code_length = u4(bytes, body + 4);
                let code = body + 8;
                let count = u2(bytes, code + code_length);
                assert_eq!(count, 5, "`one()` has the five rows the patrol recorded");
                return OneCode {
                    code,
                    table: code + code_length + 2,
                    pool_end,
                    throwable_classes: classes
                        .into_iter()
                        .filter_map(|(class, name)| {
                            (utf8[name as usize].as_deref() == Some("java/lang/Throwable"))
                                .then_some(class)
                        })
                        .collect(),
                };
            }
            at = body + length;
        }
    }
    panic!("`one(Ljava/lang/String;)Ljava/lang/String;` has a `Code` attribute")
}

#[test]
fn the_original_header_cap_reuses_preparation_and_the_actual_boundary_stops() {
    let ample = class_source_with_header_cap(JAVAC23, task_limits(&[]).unwrap().class_headers);
    assert!(matches!(ample.execution, ExecutionReport::Complete { .. }));
    let needed = ample
        .usage
        .counted_usage(CountedBudgetDimension::ClassHeaders);
    assert!(needed > 0 && needed <= 10);

    // Every member consumes the same prepared class, rather than re-reading its own header.
    for cap in [10, needed] {
        let report = class_source_with_header_cap(JAVAC23, cap);
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
        assert_eq!(report.text, ample.text);
        assert_eq!(
            report
                .usage
                .counted_usage(CountedBudgetDimension::ClassHeaders),
            needed
        );
        assert_eq!(
            report
                .usage
                .counted_usage(CountedBudgetDimension::MethodBodies),
            ample
                .usage
                .counted_usage(CountedBudgetDimension::MethodBodies)
        );
        assert_eq!(report.methods.len(), ample.methods.len());
        for (actual, expected) in report.methods.iter().zip(&ample.methods) {
            assert_eq!(actual.item.identity, expected.item.identity);
            assert_eq!(actual.text, expected.text);
            match (&actual.outcome, &expected.outcome) {
                (
                    ClassSourceOutcome::Recovered { report: actual, .. },
                    ClassSourceOutcome::Recovered {
                        report: expected, ..
                    },
                ) => {
                    assert_eq!(actual.content, expected.content);
                    assert_eq!(actual.source_map, expected.source_map);
                    assert!(matches!(actual.execution, ExecutionReport::Complete { .. }));
                }
                other => panic!("the fixture's members have recovery reports: {other:?}"),
            }
        }
    }

    let (execution, diagnostics) = match class_source_outcome_with_header_cap(JAVAC23, needed - 1) {
        OperationOutcome::Incomplete(candidates) => (candidates.execution, candidates.diagnostics),
        OperationOutcome::Performed(report) => (report.execution, report.diagnostics),
        other => panic!("a header boundary cannot make a unique class ambiguous: {other:?}"),
    };
    let ExecutionReport::Partial {
        reason:
            TerminationReason::BudgetExceeded {
                dimension: jarde_reader::budget::BudgetDimension::ClassHeaders,
            },
        usage,
    } = &execution
    else {
        panic!("the measured header boundary reports its actual stop: {execution:?}");
    };
    assert_eq!(
        usage.counted_usage(CountedBudgetDimension::ClassHeaders),
        needed - 1
    );
    eprintln!(
        "class header boundary: complete={needed} stopped={}",
        usage.counted_usage(CountedBudgetDimension::ClassHeaders)
    );
    assert!(
        diagnostics
            .iter()
            .any(|item| item.code == "budget_exceeded_class_headers")
    );
}
