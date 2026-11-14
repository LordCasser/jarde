//! The straight-increment finally: one catch-all row over a body no instruction of which can
//! raise, two equal pure-`iinc` cleanup copies, and the run continuing at one block of its own.
//!
//! The sources compile at test time with the runtime `javac`, so the layouts stay auditable, and
//! the positive shape is controlled-rebuilt and executed beside the original to compare what the
//! recovered text answers with what the class answers.

use std::collections::BTreeSet;

use jarde_java::{
    DeclaringClass, MethodFacts, RecoveryEvidenceRequest, RecoveryFacts, RecoveryRequest,
    StopReason, pass::JAVA_8, recover,
};
use jarde_jvm::engine::analyze_method_ir;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest, Quality};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, CancellationToken, Limits};
use jarde_reader::model::{
    ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId,
    PhysicalVariant,
};
use jarde_reader::view::{
    DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode, MultiReleasePolicy,
    PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
};

/// The javac 8 lowering the certificate reads: the lead initialises the one incremented local,
/// the body is one `iinc` the single catch-all row covers, the normal copy and the handler's copy
/// are the same `iinc`, and the transfer hands the run to the `iload; ireturn` block.
const BASE_SOURCE: &str = r#"
public class StraightIncrementMorph {

    public static int probe(int seed) {
        int value = seed;
        try {
            value += 1;
        } finally {
            value += 3;
        }
        return value;
    }
}
"#;

/// The copies' amounts are the source's own: the body's increment is not one of the two copies,
/// so the body writing `+ 5` under a `finally` writing `+ 7` is the same shape.
const RENAMED_AMOUNT_SOURCE: &str = r#"
public class StraightIncrementMorphAmounts {

    public static int probe(int seed) {
        int value = seed;
        try {
            value += 5;
        } finally {
            value += 7;
        }
        return value;
    }
}
"#;

/// A longer lead moves every coordinate after it: the certificate reads the row and the copies,
/// not the sample's offsets.
const LEAD_DRIFT_SOURCE: &str = r#"
public class StraightIncrementMorphDrift {

    public static int probe(int seed) {
        int pad = seed * 2;
        int value = seed + pad;
        try {
            value += 1;
        } finally {
            value += 3;
        }
        return value;
    }
}
"#;

/// The copies' amounts past the short `iinc` form: both copies are `wide iinc` of the same slot
/// and amount, which the certificate reads as one `Operation` per instruction.
const WIDE_SOURCE: &str = r#"
public class StraightIncrementMorphWide {

    public static int probe(int seed) {
        int value = seed;
        try {
            value += 200;
        } finally {
            value += 300;
        }
        return value;
    }
}
"#;

/// The `finally` body calls: the cleanup is not a pure increment run, and no single-row
/// certificate of this family claims a copy with an invocation in it.
const INVOKE_CLEANUP_SOURCE: &str = r#"
public class StraightIncrementMorphInvoke {

    static void noise() {
    }

    public static int probe(int seed) {
        int value = seed;
        try {
            value += 1;
        } finally {
            noise();
        }
        return value;
    }
}
"#;

/// The body returns its own value, so the normal path completes in a saved return — a completion
/// form the straight-increment certificate does not state.
const TRY_RETURN_SOURCE: &str = r#"
public class StraightIncrementMorphTryReturn {

    public static int probe(int seed) {
        int value = seed;
        try {
            value += 1;
            return value;
        } finally {
            value += 3;
        }
    }
}
"#;

fn limits() -> Limits {
    Limits {
        input_bytes: 1 << 20,
        archive_entries: 100,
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
        analysis_steps: 1 << 22,
        normalization_clones: 1 << 20,
        nested_depth: 8,
        dependency_depth: 4,
        elapsed_millis: u64::MAX,
    }
}

/// The base morph's source with the class renamed, so the byte-level deformations compile under
/// their own names without restating the shape.
fn renamed_base(class: &str) -> String {
    BASE_SOURCE.replace("StraightIncrementMorph", class)
}

/// One build directory per call, unique across the suite's parallel tests: the clock's nanos
/// name it, and an atomic counter separates the calls one nanos cannot.
static BUILD_SEQUENCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn compile_morph(source: &str, class: &str) -> Vec<u8> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let sequence = BUILD_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "jarde-sif-morph-{}-{nonce}-{sequence}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("the morph build directory is created");
    let source_path = directory.join(format!("{class}.java"));
    std::fs::write(&source_path, source).expect("the morph source is written");
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(&source_path)
        .current_dir(&directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = std::fs::read(directory.join(format!("{class}.class"))).expect("the morph is read");
    std::fs::remove_dir_all(&directory).expect("the morph build directory is removed");
    bytes
}

fn recover_probe(class: &[u8], class_name: &str) -> jarde_java::RecoveryReport {
    let mut budget = Budget::new(limits());
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("the morph opens");
    let method = PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        },
        name: JvmBytes(b"probe".to_vec()),
        descriptor: JvmBytes(b"(I)I".to_vec()),
    };
    let domain = LoadDomain {
        loader: LoaderId("app".into()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let analysis = analyze_method_ir(
        std::slice::from_ref(&snapshot),
        &MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the morph analyzes");
    let facts = RecoveryFacts::new(
        MethodFacts::new("probe", "(I)I", 1)
            .with_access_flags(0x0009)
            .with_declaring_class(DeclaringClass::new(class_name, 0x0021)),
    );
    recover(
        &RecoveryRequest::new(
            analysis.ir(),
            &facts,
            JAVA_8,
            RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
        )
        .with_evidence(RecoveryEvidenceRequest::all()),
        &mut budget,
    )
}

fn assert_one_finally(report: &jarde_java::RecoveryReport) {
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(
        report.regions.iter().all(|region| region.structured),
        "{}",
        report.text
    );
    assert!(report.fallbacks.is_empty(), "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert!(!report.text.contains("catch"), "{}", report.text);
    assert!(report.text.contains("} finally {"), "{}", report.text);
}

/// Rewrites the handler copy's `iinc` amount, so the two cleanup copies are the same run of
/// increments except one amount: the shape the certificate reads stops being two copies of one
/// statement. The scan finds the copies by their own bytes rather than a sample's offsets.
fn rewrite_handler_increment_amount(class: &[u8], from: i8, to: i8) -> Vec<u8> {
    let pattern = [0x84u8, 0x01, from as u8];
    let copies: Vec<usize> = class
        .windows(3)
        .enumerate()
        .filter(|(_, window)| *window == pattern)
        .map(|(position, _)| position)
        .collect();
    assert_eq!(
        copies.len(),
        2,
        "the normal and the handler copy state the same amount"
    );
    let mut rewritten = class.to_vec();
    rewritten[copies[1] + 2] = to as u8;
    rewritten
}

/// Adds the resource lowering's second catch-all row — the one covering only the handler's own
/// binding store — so the table states two catch-all rows and the one-row certificate's entry
/// never asks the shape.
fn add_handler_binding_row(class: &[u8]) -> Vec<u8> {
    // The probe body's own bytes: the lead, the body increment, the copies, the transfer, the
    // handler and the return, read back from the compiled morph (`goto` names the handler-bound
    // layout's own continuation).
    let code: [u8; 19] = [
        0x1a, 0x3c, 0x84, 0x01, 0x01, 0x84, 0x01, 0x03, 0xa7, 0x00, 0x09, 0x4d, 0x84, 0x01, 0x03,
        0x2c, 0xbf, 0x1b, 0xac,
    ];
    let position = class
        .windows(code.len())
        .position(|window| window == code)
        .expect("the probe body's code bytes are in the class file");
    // The exception table follows the code array: one row today. The Code attribute's own length
    // field sits four header fields (name, length, stack, locals) ahead of the code length field,
    // which is four bytes ahead of the code array itself.
    let table_length_at = position + code.len();
    let current = u16::from_be_bytes([class[table_length_at], class[table_length_at + 1]]);
    assert_eq!(current, 1, "the lowering states exactly one row");
    let attribute_length_at = position - 12;
    let attribute_length = u32::from_be_bytes([
        class[attribute_length_at],
        class[attribute_length_at + 1],
        class[attribute_length_at + 2],
        class[attribute_length_at + 3],
    ]);
    let mut rewritten = Vec::with_capacity(class.len() + 8);
    rewritten.extend_from_slice(&class[..table_length_at]);
    rewritten.extend_from_slice(&2u16.to_be_bytes());
    rewritten.extend_from_slice(&class[table_length_at + 2..table_length_at + 10]);
    // The resource lowering's row over the handler's binding store: `[11, 12) → 11, any`.
    rewritten.extend_from_slice(&[0x00, 0x0b, 0x00, 0x0c, 0x00, 0x0b, 0x00, 0x00]);
    rewritten.extend_from_slice(&class[table_length_at + 10..]);
    let attribute_length = attribute_length + 8;
    rewritten[attribute_length_at..attribute_length_at + 4]
        .copy_from_slice(&attribute_length.to_be_bytes());
    rewritten
}

fn straight_increment_finally_recovers_with_one_clause_and_full_provenance()
-> (jarde_java::RecoveryReport, Vec<u32>) {
    let class = compile_morph(BASE_SOURCE, "StraightIncrementMorph");
    let report = recover_probe(&class, "StraightIncrementMorph");
    assert_one_finally(&report);
    // The body holds one statement, the `finally` one, and the run continues at the return.
    assert!(
        report.text.contains("local1 = local1 + 1;"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("local1 = local1 + 3;"),
        "{}",
        report.text
    );
    assert!(report.text.contains("return local1;"), "{}", report.text);
    let body_open = report
        .text
        .find("try {")
        .expect("the statement's braces are written");
    let finally_open = report
        .text
        .find("} finally {")
        .expect("the clause is written");
    assert!(
        report.text[body_open..finally_open]
            .matches("local1 = local1 + 1;")
            .count()
            == 1,
        "the body states exactly its own increment:\n{}",
        report.text
    );
    assert!(
        report.text[finally_open..]
            .matches("local1 = local1 + 3;")
            .count()
            == 1,
        "the clause states exactly its own increment:\n{}",
        report.text
    );
    // Both copies' instructions are accounted for: the handler's copy is derived provenance of
    // the statement that took its place.
    let bcis = [0u32, 1, 2, 5, 8, 11, 12, 15, 16, 17, 18];
    for bci in bcis {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} is unmapped: {}",
            report.text
        );
    }
    (report, bcis.to_vec())
}

#[test]
fn straight_increment_finally_maps_both_copies_and_the_handler() {
    let (_, bcis) = straight_increment_finally_recovers_with_one_clause_and_full_provenance();
    let _ = bcis;
}

#[test]
fn straight_increment_finally_rebuild_runs_like_the_original() {
    let (report, _) = straight_increment_finally_recovers_with_one_clause_and_full_provenance();
    // Controlled rebuild: the recovered body compiles inside a wrapper of its own and answers
    // what the original answers over the same inputs, the boundaries included.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("jarde-sif-rerun-{}-{nonce}", std::process::id()));
    let original = directory.join("original");
    let rebuilt = directory.join("rebuilt");
    std::fs::create_dir_all(&original).expect("the original run directory is created");
    std::fs::create_dir_all(&rebuilt).expect("the rebuilt run directory is created");
    std::fs::write(original.join("StraightIncrementMorph.java"), BASE_SOURCE)
        .expect("the original source is written");
    std::fs::write(
        rebuilt.join("Rerun.java"),
        format!(
            "public class Rerun {{\n    public static int probe(int arg0) {{\n{}\n    }}\n}}\n",
            report.text
        ),
    )
    .expect("the recovered body is wrapped");
    let runner = |class: &str| {
        format!(
            "public class MorphRunner {{\n    public static void main(String[] args) {{\n        System.out.println({class}.probe(0));\n        System.out.println({class}.probe(5));\n        System.out.println({class}.probe(-7));\n        System.out.println({class}.probe(2147483647));\n    }}\n}}\n"
        )
    };
    std::fs::write(
        original.join("MorphRunner.java"),
        runner("StraightIncrementMorph"),
    )
    .expect("the original runner is written");
    std::fs::write(rebuilt.join("MorphRunner.java"), runner("Rerun"))
        .expect("the rebuilt runner is written");
    let compile = |directory: &std::path::Path, sources: &[&str]| {
        let compiled = std::process::Command::new("javac")
            .args(["--release", "8", "-g:none", "-Xlint:-options"])
            .args(sources.iter().map(|source| directory.join(source)))
            .current_dir(directory)
            .output()
            .expect("javac runs");
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
    };
    compile(
        &original,
        &["StraightIncrementMorph.java", "MorphRunner.java"],
    );
    compile(&rebuilt, &["Rerun.java", "MorphRunner.java"]);
    let run = |directory: &std::path::Path| {
        let output = std::process::Command::new("java")
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("_JAVA_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .env_remove("CLASSPATH")
            .arg("-cp")
            .arg(directory)
            .arg("MorphRunner")
            .output()
            .expect("java runs the rebuilt body");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("runner stdout is utf-8")
    };
    let original_run = run(&original);
    let rebuilt_run = run(&rebuilt);
    assert_eq!(
        original_run, "4\n9\n-3\n-2147483645\n",
        "the seeds cover the int boundaries"
    );
    assert_eq!(rebuilt_run, original_run);
    std::fs::remove_dir_all(&directory).expect("the rerun directory is removed");
}

#[test]
fn straight_increment_finally_survives_renamed_amounts() {
    let report = recover_probe(
        &compile_morph(RENAMED_AMOUNT_SOURCE, "StraightIncrementMorphAmounts"),
        "StraightIncrementMorphAmounts",
    );
    assert_one_finally(&report);
    assert!(
        report.text.contains("local1 = local1 + 5;"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("local1 = local1 + 7;"),
        "{}",
        report.text
    );
}

#[test]
fn straight_increment_finally_survives_lead_drift() {
    let report = recover_probe(
        &compile_morph(LEAD_DRIFT_SOURCE, "StraightIncrementMorphDrift"),
        "StraightIncrementMorphDrift",
    );
    assert_one_finally(&report);
    // The lead declares two locals, so the incremented one is the second: the copies' amounts are
    // the assertion, not the sample's slot numbering.
    assert!(
        report.text.contains("local2 = local2 + 1;"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("local2 = local2 + 3;"),
        "{}",
        report.text
    );
    assert!(report.text.contains("return local2;"), "{}", report.text);
}

#[test]
fn straight_increment_finally_survives_wide_increments() {
    let report = recover_probe(
        &compile_morph(WIDE_SOURCE, "StraightIncrementMorphWide"),
        "StraightIncrementMorphWide",
    );
    assert_one_finally(&report);
    assert!(
        report.text.contains("local1 = local1 + 200;"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("local1 = local1 + 300;"),
        "{}",
        report.text
    );
}

#[test]
fn unequal_copy_amounts_stay_unrecovered() {
    let class = rewrite_handler_increment_amount(
        &compile_morph(
            &renamed_base("StraightIncrementMorphUnequal"),
            "StraightIncrementMorphUnequal",
        ),
        3,
        4,
    );
    let report = recover_probe(&class, "StraightIncrementMorphUnequal");
    assert!(!report.text.contains("finally {"), "{}", report.text);
    // The handler copy nothing can enter is named beside the flat statements, the way the
    // baseline states it.
    assert!(report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(report.quality, Quality::Fallback, "{}", report.text);
}

#[test]
fn two_catch_all_rows_stay_unrecovered() {
    let class = add_handler_binding_row(&compile_morph(
        &renamed_base("StraightIncrementMorphTwoRows"),
        "StraightIncrementMorphTwoRows",
    ));
    let report = recover_probe(&class, "StraightIncrementMorphTwoRows");
    assert!(!report.text.contains("finally {"), "{}", report.text);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(report.quality, Quality::Fallback, "{}", report.text);
}

#[test]
fn invoke_cleanup_stays_unrecovered() {
    let report = recover_probe(
        &compile_morph(INVOKE_CLEANUP_SOURCE, "StraightIncrementMorphInvoke"),
        "StraightIncrementMorphInvoke",
    );
    assert!(!report.text.contains("finally {"), "{}", report.text);
}

#[test]
fn body_return_stays_unrecovered() {
    let report = recover_probe(
        &compile_morph(TRY_RETURN_SOURCE, "StraightIncrementMorphTryReturn"),
        "StraightIncrementMorphTryReturn",
    );
    assert!(!report.text.contains("finally {"), "{}", report.text);
}

#[test]
fn straight_increment_finally_budget_and_cancellation_discard_partial_output() {
    let class = compile_morph(
        &renamed_base("StraightIncrementMorphBudget"),
        "StraightIncrementMorphBudget",
    );
    let recover =
        |budget| recover_probe_with_budget(&class, "StraightIncrementMorphBudget", budget);
    let mut tiny = limits();
    tiny.analysis_steps = 1;
    let stopped = recover(Budget::new(tiny));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover(Budget::with_cancellation_token(limits(), token));
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
}

fn recover_probe_with_budget(
    class: &[u8],
    class_name: &str,
    recovery_budget: Budget,
) -> jarde_java::RecoveryReport {
    let mut budget = Budget::new(limits());
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("the morph opens");
    let method = PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        },
        name: JvmBytes(b"probe".to_vec()),
        descriptor: JvmBytes(b"(I)I".to_vec()),
    };
    let domain = LoadDomain {
        loader: LoaderId("app".into()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let analysis = analyze_method_ir(
        std::slice::from_ref(&snapshot),
        &MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the morph analyzes");
    let facts = RecoveryFacts::new(
        MethodFacts::new("probe", "(I)I", 1)
            .with_access_flags(0x0009)
            .with_declaring_class(DeclaringClass::new(class_name, 0x0021)),
    );
    let mut budget = recovery_budget;
    recover(
        &RecoveryRequest::new(
            analysis.ir(),
            &facts,
            JAVA_8,
            RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
        )
        .with_evidence(RecoveryEvidenceRequest::all()),
        &mut budget,
    )
}

/// The blocks every positive case owns: the statement's own block and the handler, with the
/// continuation left to the run — read once, from the base report, so the claim stays checked
/// beside the presentation that depends on it.
#[test]
fn straight_increment_finally_claims_the_handler_and_leaves_the_continuation() {
    let (report, _) = straight_increment_finally_recovers_with_one_clause_and_full_provenance();
    let blocks: BTreeSet<u32> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    for bci in [0, 11, 17] {
        assert!(
            blocks.contains(&bci),
            "BCI {bci} is owned by a region: {:?}\n{}",
            blocks,
            report.text
        );
    }
}
