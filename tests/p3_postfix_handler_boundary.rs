//! Java 8 regression for a postfix candidate whose handler starts inside the candidate chain.
//! The frozen class has a patched update() exception table; its only permanent binary is the
//! subject class under test.

use jarde::*;
use jarde_reader::classfile::{
    BytecodeInspection, BytecodeStop, MethodSelector, inspect_method_bytecode,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

const FIXTURE: &[u8] =
    include_bytes!("fixtures/p3-postfix-handler-boundary/v8/PostfixHandlerBoundary.class");
const EXPECTED_RUNTIME: &str = "escaped=IllegalArgumentException\ncalls=2\n";

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults to a bounded budget")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("the verifier-valid Java 8 class opens as a standalone class")
}

fn class_source_of(snapshot: &ArtifactSnapshot) -> ClassSourceReport {
    class_source_under(snapshot, RecoveryEvidenceRequest::all())
}

/// One class-source presentation of one standalone class under one evidence selection.
fn class_source_under(
    snapshot: &ArtifactSnapshot,
    evidence: RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("PostfixHandlerBoundary"),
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
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &evidence,
            &mut budget(),
        )
        .expect("a valid class-source request is answered")
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!(
            "one standalone class has {} candidates",
            candidates.candidates.len()
        ),
        OperationOutcome::Incomplete(candidates) => panic!(
            "one standalone class has an unfinished selection with {} candidates",
            candidates.candidates.len()
        ),
    }
}

fn update(report: &ClassSourceReport) -> &ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"update")
        .expect("update method exists")
}

/// `update()I`'s original `Code`, located through the reader's own instruction offsets.
fn update_code(bytes: &[u8]) -> BytecodeInspection {
    let mut budget = budget();
    let code = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(b"update".to_vec()),
            descriptor: JvmBytes(b"()I".to_vec()),
        },
        &mut budget,
    )
    .expect("update()I declares one inspectable Code attribute");
    assert_eq!(
        code.exception_handlers.len(),
        1,
        "the frozen class declares one handler"
    );
    code
}

/// The frozen class with one byte of `update()I`'s own `Code` array replaced in memory.
///
/// The offset is the reader's `code_span` for that member, so the test writes no second copy of
/// the class and no production parser reads the patched bytes differently from the real ones.
fn with_opcode(bci: u32, from: u8, to: u8) -> Vec<u8> {
    let code = update_code(FIXTURE);
    assert!(
        code.stopped_at.is_none(),
        "the original instruction scan is complete"
    );
    let at = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == bci)
        .unwrap_or_else(|| panic!("the original Code has an instruction at BCI {bci}"));
    assert_eq!(at.opcode, from, "the original opcode at BCI {bci}");
    let offset = usize::try_from(code.code_span.start + u64::from(bci))
        .expect("the Code array offset fits usize");
    let mut bytes = FIXTURE.to_vec();
    assert_eq!(bytes[offset], from);
    bytes[offset] = to;
    bytes
}

fn temp_dir() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after the epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "jarde-postfix-handler-boundary-{}-{nonce}",
        std::process::id()
    ))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = temp_dir();
        fs::create_dir(&path).expect("create temporary Java comparison directory");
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

fn execute_original() -> String {
    let scratch = Scratch::new();
    fs::write(scratch.path().join("PostfixHandlerBoundary.class"), FIXTURE)
        .expect("copy frozen Java 8 subject class");
    let output = Command::new("java")
        .args(["-Xverify:all", "-classpath"])
        .arg(scratch.path())
        .arg("PostfixHandlerBoundary")
        .output()
        .expect("java is available");
    assert!(
        output.status.success(),
        "verified original class execution failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the runner output is UTF-8")
}

#[test]
fn exception_handler_boundary_inside_postfix_chain_is_refused_with_real_bcis() {
    let runtime = execute_original();
    assert_eq!(
        runtime, EXPECTED_RUNTIME,
        "frozen JVM boundary behavior drifted"
    );

    let report = class_source_of(&open(FIXTURE));
    let member = update(&report);
    assert!(
        member.text.contains("@bytecode"),
        "the cross-handler candidate must remain quoted with its physical source:\n{}",
        member.text
    );
    assert!(
        !member.text.contains("return a()[i()]++"),
        "the candidate must not be folded into the handler body:\n{}",
        member.text
    );
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!(
            "the refusal should retain a recovery report: {:?}",
            member.outcome
        );
    };
    assert_eq!(
        body.content,
        RecoveryContent::ExplanationOnly,
        "{}",
        member.text
    );
    assert!(
        body.fallbacks.contains(&"jre_guard_resource_init"),
        "the producer block should be refused by its actual guard: {:?}",
        body.fallbacks
    );
    assert!(
        body.fallbacks.contains(&"jre_region_uncovered_blocks"),
        "the exception handler block should be reported as uncovered: {:?}",
        body.fallbacks
    );
    for bci in [0, 3, 6, 7, 8, 9, 10, 11, 12, 13] {
        assert!(
            !body.source_map.of_bci(bci).is_empty(),
            "update dropped physical refusal-region BCI {bci}: {:?}",
            body.source_map.segments()
        );
    }
}

/// `update()I`'s handler covers `[7, 12)` and starts at BCI 13. Case D replaces BCI 14, inside the
/// handler, with `0xcb`: the reader stops there and publishes the decoded prefix `[0, 14)`. Case E
/// moves the same corruption to the handler entry, 13.
///
/// Both selections write the same explanation-only text and the same fallback codes; `essential`
/// materializes no Regions or source map, `all` materializes two fallback regions, each quoted by
/// exactly its own physical instruction BCIs and nothing from the undecoded tail.
#[test]
fn a_stopped_prefix_scan_publishes_only_the_trusted_prefix_under_both_evidence_selections() {
    let bytes = with_opcode(14, 0x02, 0xcb);
    let code = update_code(&bytes);
    let Some(BytecodeStop::Instructions {
        bci, code: reason, ..
    }) = &code.stopped_at
    else {
        panic!(
            "0xcb at BCI 14 must stop the instruction scan: {:?}",
            code.stopped_at
        )
    };
    assert_eq!(*bci, 14);
    assert_eq!(reason, "classfile_instruction_decode");
    assert_eq!(
        code.instructions.last().map(|instruction| instruction.bci),
        Some(13),
        "the decoded prefix ends right before the corruption"
    );

    let snapshot = open(&bytes);
    let all = class_source_of(&snapshot);
    let essential = class_source_under(&snapshot, RecoveryEvidenceRequest::essential());
    let ClassSourceOutcome::Recovered { report: body, .. } = &update(&all).outcome else {
        panic!(
            "the D corruption is refused by regions, {:?}",
            update(&all).outcome
        )
    };
    assert_eq!(update(&essential).text, update(&all).text);
    assert_eq!(body.content, RecoveryContent::ExplanationOnly);
    let ClassSourceOutcome::Recovered {
        report: essential_body,
        ..
    } = &update(&essential).outcome
    else {
        panic!(
            "the essential selection must keep the same recovery outcome: {:?}",
            update(&essential).outcome
        )
    };
    assert_eq!(
        essential_body.fallbacks, body.fallbacks,
        "evidence selection changed the fallback codes"
    );
    assert!(
        essential_body.regions.is_empty(),
        "essential materializes no Regions"
    );
    assert!(
        essential_body.source_map.is_empty(),
        "essential materializes no source map: {:?}",
        essential_body.source_map.segments()
    );
    assert_eq!(
        body.regions.len(),
        2,
        "all materializes two fallback regions"
    );

    for (code, blocks, bcis) in [
        (
            "jre_guard_resource_init",
            &[0][..],
            &[0, 3, 6, 7, 8, 9, 10, 11, 12][..],
        ),
        ("jre_region_uncovered_blocks", &[13][..], &[13][..]),
    ] {
        assert!(
            body.fallbacks.contains(&code),
            "{code}: {:?}",
            body.fallbacks
        );
        let region = body
            .regions
            .iter()
            .find(|region| region.code == Some(code))
            .unwrap_or_else(|| panic!("no Region for {code}"));
        assert_eq!(region.blocks, blocks, "{code}");
        let message = region.message.as_deref().unwrap();
        let quote = body
            .source_map
            .segments()
            .iter()
            .find(|segment| {
                segment
                    .text(&body.text)
                    .lines()
                    .any(|line| line.trim().strip_prefix("// ") == Some(message))
            })
            .unwrap_or_else(|| panic!("no segment quotes the {code} Region"));
        let quoted: Vec<u32> = quote
            .text(&body.text)
            .lines()
            .find_map(|line| line.trim().strip_prefix("// @bytecode "))
            .unwrap()
            .split_whitespace()
            .map(|bci| bci.parse().unwrap())
            .collect();
        assert_eq!(quoted, bcis, "{code}: quote text BCIs");
        let origins = quote.origin();
        for anchor in std::iter::once(origins.primary()).chain(origins.derived()) {
            let method = anchor
                .method()
                .expect("{code}: the quote anchors name update()I");
            assert_eq!(
                (method.name.0.as_slice(), method.descriptor.0.as_slice()),
                (b"update".as_slice(), b"()I".as_slice()),
                "{code}"
            );
        }
        let bcis: std::collections::BTreeSet<u32> = bcis.iter().copied().collect();
        assert_eq!(quote.origin().bcis(), bcis, "{code}: quote source map");
    }
    for bci in [0, 3, 6, 7, 8, 9, 10, 11, 12, 13] {
        assert!(
            !body.source_map.of_bci(bci).is_empty(),
            "the trusted prefix must keep BCI {bci}: {:?}",
            body.source_map.segments()
        );
    }
    for bci in [14, 15] {
        assert!(
            body.source_map
                .segments()
                .iter()
                .all(|segment| segment.mentions(bci).is_none()),
            "no segment may claim the undecoded tail BCI {bci}: {:?}",
            body.source_map.segments()
        );
    }
}

/// The same corruption one byte earlier, on the handler entry `astore_1` itself: the raw CFG has
/// no complete handler block, no canonical table exists, and the public answer is the stop with no
/// artifact — no text, no source, no fallback. Only the Engine path is asserted here: the reader's
/// own scan of this body is not what the public result depends on.
#[test]
fn a_corruption_at_the_handler_entry_stops_the_public_answer_before_any_artifact() {
    let bytes = with_opcode(13, 0x4b, 0xcb);
    let report = class_source_of(&open(&bytes));
    let member = update(&report);
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!("expected a recovery report, got {:?}", member.outcome)
    };
    assert_eq!(
        body.outcome,
        RecoveryOutcome::Stopped(StopReason::IrTableMissing { table: "canonical" })
    );
    assert_eq!(body.text, "");
    assert!(
        body.source_map.is_empty(),
        "{:?}",
        body.source_map.segments()
    );
    assert!(body.fallbacks.is_empty(), "{:?}", body.fallbacks);
    assert!(body.regions.is_empty(), "{:?}", body.regions);
}
