//! Two proved forward statement bypasses are ordinary nested `if`s.
//!
//! The public Engine recovers frozen Java 8 class files. Positive bodies are recompiled from the
//! complete report text and run against the original class on each path.

use jarde_java::{
    DeclaringClass, MethodFacts, RecoveryEvidenceRequest, RecoveryFacts, RecoveryReport,
    RecoveryRequest, pass::JAVA_8, recover,
};
use jarde_jvm::engine::analyze_method_ir;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, Limits};
use jarde_reader::classfile::MethodCodeFacts;
use jarde_reader::model::{
    ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId,
    PhysicalVariant,
};
use jarde_reader::view::{
    DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode, MultiReleasePolicy,
    PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
};

const MODERN: &[u8] =
    include_bytes!("fixtures/recover-nonloop-labeled-blocks/modern/LabeledWitness.class");
const CORRETTO: &[u8] =
    include_bytes!("fixtures/recover-nonloop-labeled-blocks/corretto8/LabeledWitness.class");
const SHIFTED: &[u8] =
    include_bytes!("fixtures/recover-nonloop-labeled-blocks/morph/ShiftedMarks.class");
const GUARDED: &[u8] =
    include_bytes!("fixtures/recover-nonloop-labeled-blocks/negative/GuardedLabels.class");
const STACK_JOIN: &[u8] =
    include_bytes!("fixtures/recover-nonloop-labeled-blocks/negative/StackJoin.class");

const WITNESS_OUTPUT: &str = "\
111
outer
inner
after-first
after-second
after-inner
after-outer
100
outer
inner
after-outer
110
outer
inner
after-first
after-inner
after-outer
6
";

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
        analysis_steps: 1 << 20,
        normalization_clones: 1 << 20,
        nested_depth: 16,
        dependency_depth: 8,
        elapsed_millis: u64::MAX,
    }
}

struct RecoveredMethod {
    report: RecoveryReport,
    /// Unconditional `goto` / `goto_w` instructions and their bytecode targets.
    transfers: Vec<(u32, u32)>,
}

fn recover_method(class: &[u8], owner: &str, name: &str, descriptor: &str) -> RecoveredMethod {
    let mut budget = Budget::new(limits());
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("fixture opens");
    let method = PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: u64::try_from(class.len()).expect("fixture length fits"),
            },
            variant: PhysicalVariant::Base,
        },
        name: JvmBytes(name.as_bytes().to_vec()),
        descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
    };
    let domain = LoadDomain {
        loader: LoaderId("app".to_string()),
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
    .expect("fixture method analysis completes");
    let transfers = unconditional_transfers(
        analysis
            .ir()
            .code()
            .expect("the method publishes its bytecode"),
    );
    let facts = RecoveryFacts::new(
        MethodFacts::new(name, descriptor, 1)
            .with_access_flags(0x0008)
            .with_declaring_class(DeclaringClass::new(owner, 0x0021)),
    );
    let report = recover(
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
    );
    RecoveredMethod { report, transfers }
}

fn unconditional_transfers(code: &MethodCodeFacts) -> Vec<(u32, u32)> {
    code.instructions
        .iter()
        .zip(code.operands())
        .filter(|(instruction, _)| matches!(instruction.opcode, 0xa7 | 0xc8))
        .map(|(instruction, operands)| {
            let offset = operands
                .branch_offset
                .expect("goto and goto_w publish a branch offset");
            let target = i64::from(instruction.bci) + i64::from(offset);
            (
                instruction.bci,
                u32::try_from(target).expect("a forward target fits"),
            )
        })
        .collect()
}

fn assert_nested_bypass(recovered: &RecoveredMethod, shared_tail: &str) {
    let report = &recovered.report;
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(
        !report.text.contains("@bytecode") && !report.text.contains("do not form a closed value"),
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("if (").count(), 2, "{}", report.text);
    assert!(
        report.regions.iter().all(|region| region.structured),
        "{:?}",
        report.regions
    );
    assert_eq!(
        recovered.transfers.len(),
        2,
        "the method has two physical bypass transfers: {:?}",
        recovered.transfers
    );
    let mut targets = Vec::new();
    for &(bci, target) in &recovered.transfers {
        let derived = report.source_map.derived_of_bci(bci);
        assert!(
            derived
                .iter()
                .any(|segment| { segment.text(&report.text).trim_start().starts_with("if (") }),
            "transfer {bci} -> {target} is not carried by an if\n{}",
            report.text
        );
        assert!(
            !report.source_map.direct_of_bci(target).is_empty(),
            "transfer target {target} has no direct source\n{}",
            report.text
        );
        targets.push(target);
    }
    targets.sort_unstable();
    assert!(targets[0] < targets[1], "the two joins are distinct");
    assert_eq!(
        report.text.matches(shared_tail).count(),
        1,
        "the shared tail {shared_tail:?} is missing or duplicated\n{}",
        report.text
    );
    let shared = *targets.last().expect("two targets");
    assert!(
        !report.source_map.direct_of_bci(shared).is_empty(),
        "the later join {shared} is the shared tail and has no direct source\n{}",
        report.text
    );
}

fn assert_loop_label(recovered: &RecoveredMethod) {
    let report = &recovered.report;
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(
        report.text.contains("break loop"),
        "the loop label regressed\n{}",
        report.text
    );
    assert!(
        !report.text.contains("do not form a closed value") && !report.text.contains("@bytecode"),
        "{}",
        report.text
    );
    assert!(
        report.regions.iter().all(|region| region.structured),
        "{:?}",
        report.regions
    );
}

fn assert_closed_value_refusal(recovered: &RecoveredMethod) {
    let report = &recovered.report;
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(
        report.text.contains(
            "the intermediate join, bridge and outer conditional do not form a closed value"
        ),
        "the boundary did not reach the intermediate-join refusal\n{}",
        report.text
    );
    assert!(
        report.text.contains("@bytecode"),
        "the refusal did not keep the low-level evidence\n{}",
        report.text
    );
}

fn javac(directory: &std::path::Path, sources: &[std::path::PathBuf]) {
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .args(sources)
        .current_dir(directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
}

fn run_main(directory: &std::path::Path, class_name: &str) -> String {
    let output = std::process::Command::new("java")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("CLASSPATH")
        .arg("-cp")
        .arg(directory)
        .arg(class_name)
        .output()
        .expect("java runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("stdout is utf-8")
}

fn recompile_and_compare(
    class_name: &str,
    original: &[u8],
    methods: &[(&str, &str)],
    driver: &str,
) -> String {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "jarde-nonloop-labeled-{class_name}-{}-{nonce}",
        std::process::id()
    ));
    let original_dir = root.join("original");
    let rebuilt_dir = root.join("rebuilt");
    std::fs::create_dir_all(&original_dir).expect("original directory");
    std::fs::create_dir_all(&rebuilt_dir).expect("rebuilt directory");
    std::fs::write(original_dir.join(format!("{class_name}.class")), original)
        .expect("original class is written");
    let mut source = format!("public class {class_name} {{\n");
    for (signature, body) in methods {
        source.push_str("    ");
        source.push_str(signature);
        source.push('\n');
        source.push_str(body);
        if !body.ends_with('\n') {
            source.push('\n');
        }
    }
    source.push_str("}\n");
    std::fs::write(rebuilt_dir.join(format!("{class_name}.java")), &source)
        .expect("recovered source is written");
    javac(
        &rebuilt_dir,
        &[rebuilt_dir.join(format!("{class_name}.java"))],
    );
    for directory in [&original_dir, &rebuilt_dir] {
        std::fs::write(directory.join("Drive.java"), driver).expect("driver is written");
        javac(directory, &[directory.join("Drive.java")]);
    }
    let original_out = run_main(&original_dir, "Drive");
    let rebuilt_out = run_main(&rebuilt_dir, "Drive");
    assert_eq!(original_out, rebuilt_out, "recovered source:\n{source}");
    std::fs::remove_dir_all(&root).expect("temp run directory is removed");
    rebuilt_out
}

#[test]
fn modern_and_corretto_witnesses_recompile_to_the_original_paths() {
    assert_ne!(
        MODERN, CORRETTO,
        "the two Java 8 compilers did not produce distinct frozen class files"
    );
    for (label, class) in [("modern", MODERN), ("corretto", CORRETTO)] {
        let two = recover_method(class, "LabeledWitness", "twoLabels", "(I)I");
        let effects = recover_method(class, "LabeledWitness", "effects", "(I)V");
        let loop_label = recover_method(class, "LabeledWitness", "loopLabel", "(I)I");
        assert_nested_bypass(&two, "return");
        assert_nested_bypass(&effects, "after-outer");
        assert_loop_label(&loop_label);
        let output = recompile_and_compare(
            "LabeledWitness",
            class,
            &[
                ("static int twoLabels(int arg0)", two.report.text.as_str()),
                (
                    "static void effects(int arg0)",
                    effects.report.text.as_str(),
                ),
                (
                    "static int loopLabel(int arg0)",
                    loop_label.report.text.as_str(),
                ),
            ],
            r#"public class Drive {
    public static void main(String[] args) {
        for (int selector = 0; selector <= 2; ++selector) {
            System.out.println(LabeledWitness.twoLabels(selector));
            LabeledWitness.effects(selector);
        }
        System.out.println(LabeledWitness.loopLabel(4));
    }
}
"#,
        );
        assert_eq!(
            output, WITNESS_OUTPUT,
            "{label} diverged from the frozen paths"
        );
    }
}

#[test]
fn renamed_values_and_shifted_offsets_recompile_to_the_original_paths() {
    let choose = recover_method(SHIFTED, "ShiftedMarks", "choose", "(I)I");
    let marks = recover_method(SHIFTED, "ShiftedMarks", "marks", "(I)V");
    let spin = recover_method(SHIFTED, "ShiftedMarks", "spin", "(I)I");
    assert_nested_bypass(&choose, "return");
    assert_nested_bypass(&marks, "tail");
    assert_loop_label(&spin);
    let output = recompile_and_compare(
        "ShiftedMarks",
        SHIFTED,
        &[
            ("static int choose(int arg0)", choose.report.text.as_str()),
            ("static void marks(int arg0)", marks.report.text.as_str()),
            ("static int spin(int arg0)", spin.report.text.as_str()),
        ],
        r#"public class Drive {
    public static void main(String[] args) {
        for (int mark : new int[] {0, 3, 4, 5}) {
            System.out.println(ShiftedMarks.choose(mark));
            ShiftedMarks.marks(mark);
        }
        System.out.println(ShiftedMarks.spin(4));
    }
}
"#,
    );
    assert!(output.contains("0:51"), "{output}");
    assert!(output.contains("3:40"), "{output}");
    assert!(output.contains("5:47"), "{output}");
    assert!(output.contains("4:51"), "{output}");
    assert!(output.ends_with("6\n"), "{output}");
    assert_eq!(output.matches("tail").count(), 4, "{output}");
    assert_eq!(output.matches("after-east").count(), 2, "{output}");
    assert_eq!(output.matches("after-west").count(), 3, "{output}");
}

#[test]
fn stack_join_hits_the_value_refusal_and_handler_is_not_the_bypass() {
    let guarded = recover_method(GUARDED, "GuardedLabels", "guarded", "(I)I");
    let stacked = recover_method(STACK_JOIN, "StackJoin", "choose", "(I)I");
    // The try changes the region, so this classifier never sees that tree. It still must not
    // be admitted as the ordinary nested bypass.
    assert!(
        guarded.report.produced(),
        "{:?}\n{}",
        guarded.report.outcome,
        guarded.report.text
    );
    assert!(
        guarded.report.text.contains("@bytecode") && !guarded.report.text.contains("if ("),
        "the handler was admitted as nested ifs\n{}",
        guarded.report.text
    );
    assert_closed_value_refusal(&stacked);
}
