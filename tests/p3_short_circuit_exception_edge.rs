//! A short-circuit field write protected by a real exception-table edge stays quoted as a whole.

use jarde::*;
use std::fs;
use std::process::Command;
use std::slice;

mod common;

use common::{ScratchDir, java_tool};

const CLASS: &[u8] = include_bytes!(
    "fixtures/p3-conditional-values/short-circuit-exception-edge/ExceptionShortCircuit.class"
);
const RUNNER: &str =
    include_str!("fixtures/p3-conditional-values/short-circuit-exception-edge/Runner.java");
const AND_RUNTIME: &str =
    include_str!("fixtures/p3-conditional-values/short-circuit-exception-edge/runtime-output.txt");
/// Only `left=false` evaluates the throwing RHS, so the handler path runs with `calls=1` and the
/// field keeps the value the runner stored beforehand; `left=true` skips it and stores `true`.
const OR_RUNTIME: &str =
    "left=false,returned=false,field=false,calls=1\nleft=true,returned=true,field=true,calls=0\n";

/// The frozen AND class turned into the two-test `||` shape `left || mayThrow()` inside the same
/// `try`. `javac --release 8` for that source keeps every instruction of `assign` except BCI 1,
/// which becomes `ifne 10`: the outer test now jumps to the shared true producer at 10 and falls
/// through to the throwing RHS, the inner `ifeq 14` and the single `putstatic` at 15 are unchanged,
/// and the `[0,18) -> 21` `RuntimeException` edge still covers the RHS call. Because BCI 10 becomes a
/// branch target, the verifier needs a `same` frame there: the frozen class has no frame at 10, so
/// the patch also inserts `same_frame(10)` into `StackMapTable` (entry count 4 -> 5, the following
/// `same_frame` delta 14 -> 3, attribute length 10 -> 11) and grows the `Code` attribute length by
/// one. The result passes `java -Xverify:all` (see `or_variant_runs_on_the_jvm_with_the_handler_reached_from_the_rhs`) and its `assign`
/// disassembly, exception table and StackMapTable equal `javac`'s output for the `||` source.
///
/// The handler path is reached only from the RHS: `left=false` runs `mayThrow()`, which increments
/// `calls` and throws, so the field keeps its prior value and the handler returns it (`calls=1`);
/// `left=true` skips the call and stores `true` (`calls=0`). The frozen AND class has the opposite
/// pair, so the two traces are distinguishable.
fn or_variant() -> Vec<u8> {
    /// The `assign` body prefix `iload_0; ifeq 14; invokestatic` preceded by its `Code` header.
    const CODE_HEADER: &[u8] = &[
        0x00, 0x00, 0x00, 0x42, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x1e,
    ];
    const AND_ENTRY: &[u8] = &[0x1a, 0x99, 0x00, 0x0d, 0xb8];
    const OR_ENTRY: &[u8] = &[0x1a, 0x9a, 0x00, 0x09, 0xb8];
    /// `StackMapTable` length 10, 4 entries, `same_frame(14)`, then the frame at 15.
    const AND_FRAMES: &[u8] = &[
        0x00, 0x00, 0x00, 0x0a, 0x00, 0x04, 0x0e, 0x40, 0x01, 0x45, 0x07,
    ];
    /// Length 11, 5 entries, `same_frame(10)`, `same_frame(14)`, then the unchanged frame at 15.
    const OR_FRAMES: &[u8] = &[
        0x00, 0x00, 0x00, 0x0b, 0x00, 0x05, 0x0a, 0x03, 0x40, 0x01, 0x45, 0x07,
    ];
    /// The handler class of the frame at 21, `same_frame(26)`, and the empty class attributes.
    const CLASS_TAIL: &[u8] = &[0x00, 0x1c, 0x04, 0x00, 0x00];

    fn sole(class: &[u8], needle: &[u8]) -> usize {
        let mut positions = class
            .windows(needle.len())
            .enumerate()
            .filter_map(|(index, window)| (window == needle).then_some(index));
        let position = positions
            .next()
            .expect("the frozen class contains the bytes");
        assert!(positions.next().is_none(), "the bytes occur exactly once");
        position
    }

    let entry = sole(CLASS, AND_ENTRY);
    assert_eq!(
        &CLASS[entry - CODE_HEADER.len()..entry],
        CODE_HEADER,
        "`assign` is the 30-byte body of a 66-byte Code attribute"
    );
    assert_eq!(
        CLASS[entry..entry + 0x1e]
            .iter()
            .filter(|byte| **byte == 0xb3)
            .count(),
        1,
        "`assign` keeps its single putstatic"
    );
    let frames = sole(CLASS, AND_FRAMES);
    assert_eq!(
        &CLASS[frames + AND_FRAMES.len()..],
        CLASS_TAIL,
        "the StackMapTable is the last attribute of the frozen class"
    );

    let mut class = CLASS.to_vec();
    class[entry - 12..entry - 8].copy_from_slice(&[0x00, 0x00, 0x00, 0x43]);
    class.splice(frames..frames + AND_FRAMES.len(), OR_FRAMES.iter().copied());
    class[entry..entry + OR_ENTRY.len()].copy_from_slice(OR_ENTRY);
    assert_eq!(class.len(), CLASS.len() + 1);
    class
}

fn recover() -> ClassSourceReport {
    recover_class(CLASS)
}

fn recover_class(class: &[u8]) -> ClassSourceReport {
    let mut budget = task_budget(&[]).expect("bounded default budget");
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("class opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("ExceptionShortCircuit"),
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
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("class-source request succeeds")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected outcome: {other:?}"),
    }
}

/// The two-test shared-true shape under the same real `RuntimeException` edge: the Region owns the
/// exception edge and refuses it as one unit, so the OR candidate is not emitted although the
/// unprotected `SharedTrueShortCircuit` is structured.
#[test]
fn or_short_circuit_field_write_under_exception_edge_is_refused_with_complete_evidence() {
    let report = recover_class(&or_variant());
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"assign")
        .expect("assign member");
    let ClassSourceOutcome::Recovered {
        report: recovered, ..
    } = &method.outcome
    else {
        panic!("assign did not recover: {:?}", method.outcome);
    };

    assert_ne!(
        recovered.quality,
        Quality::Structured,
        "the protected OR candidate must not be structured:\n{}",
        recovered.text
    );
    assert_eq!(recovered.fallbacks, ["jre_region_exception_edge"]);
    assert!(
        recovered.regions.iter().any(|region| {
            !region.structured
                && region.code == Some("jre_region_exception_edge")
                && [0, 4, 10, 14, 15, 21]
                    .iter()
                    .all(|bci| region.blocks.contains(bci))
        }),
        "both tests, the shared true producer, the false producer, the putstatic and the handler \
         must stay in one refused region; got {:?}",
        recovered.regions
    );
    assert!(
        recovered
            .text
            .contains("// @bytecode 0 1 4 7 10 11 14 15 18"),
        "the refused region must quote the protected range verbatim:\n{}",
        recovered.text
    );
    for bci in [0, 1, 4, 7, 10, 11, 14, 15, 18, 21, 22, 25, 26, 29] {
        assert!(
            !recovered.source_map.of_bci(bci).is_empty(),
            "refused candidate lost BCI {bci} from the complete source map"
        );
    }

    let writes: Vec<_> = recovered
        .fields
        .iter()
        .filter(|field| field.access == "write")
        .collect();
    assert_eq!(writes.len(), 1, "the original putstatic is the only write");
    let write = writes[0];
    assert_eq!((write.bci, write.is_static), (15, true));
    assert!(
        !write.presented(),
        "no field assignment was emitted: {write:?}"
    );
    assert_eq!(
        write.refusal.as_ref().map(|refusal| refusal.code),
        Some("jre_field_not_emitted")
    );
    assert!(
        !recovered.text.contains("ExceptionShortCircuit.result ="),
        "refused candidate must not emit a structured field assignment:\n{}",
        recovered.text
    );
}

/// The OR patch is verified evidence, not only IR-robustness evidence: the class passes
/// `-Xverify:all` (which rejects the bare `ifeq -> ifne` rewrite for lacking a frame at BCI 10) and
/// its trace differs from the frozen AND class exactly in which side reaches the handler.
#[test]
#[ignore = "requires JDK (JARDE_TEST_JAVA_HOME, JAVA_HOME, or PATH): run the patched class under -Xverify:all"]
fn or_variant_runs_on_the_jvm_with_the_handler_reached_from_the_rhs() {
    for (class, expected) in [(CLASS, AND_RUNTIME), (&or_variant(), OR_RUNTIME)] {
        let scratch = ScratchDir::new("short-circuit-exception-edge");
        let runner = scratch.path().join("Runner.java");
        fs::write(&runner, RUNNER).expect("write the fixture runner");
        fs::write(scratch.path().join("ExceptionShortCircuit.class"), class)
            .expect("write the class under test");
        let compiled = Command::new(java_tool("javac"))
            .args(["--release", "8"])
            .arg("-cp")
            .arg(scratch.path())
            .arg("-d")
            .arg(scratch.path())
            .arg(&runner)
            .output()
            .expect("javac starts");
        assert!(
            compiled.status.success(),
            "javac --release 8 failed:\n{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let run = Command::new(java_tool("java"))
            .args(["-Xverify:all", "-cp"])
            .arg(scratch.path())
            .arg("Runner")
            .output()
            .expect("java starts");
        assert!(
            run.status.success(),
            "java -Xverify:all failed:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected);
    }
}

#[test]
fn throwing_short_circuit_field_write_is_refused_with_complete_evidence() {
    let report = recover();
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"assign")
        .expect("assign member");
    let ClassSourceOutcome::Recovered {
        report: recovered, ..
    } = &method.outcome
    else {
        panic!("assign did not recover: {:?}", method.outcome);
    };

    assert!(
        recovered.regions.iter().any(|region| {
            !region.structured
                && region.code == Some("jre_region_exception_edge")
                && [0, 4, 10, 14, 15]
                    .iter()
                    .all(|bci| region.blocks.contains(bci))
        }),
        "the protected short-circuit field-write candidate must be refused as one region; got {:?}",
        recovered.regions
    );

    for bci in [0, 1, 4, 7, 10, 11, 14, 15] {
        assert!(
            !recovered.source_map.of_bci(bci).is_empty(),
            "refused candidate lost BCI {bci} from the complete source map"
        );
    }
    assert!(
        !recovered.text.contains("ExceptionShortCircuit.result ="),
        "refused candidate must not emit a structured field assignment:\n{}",
        recovered.text
    );
}
