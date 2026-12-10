use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use jarde_jvm::engine::analyze_method_ir;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde_jvm::method_ir::MethodIrAnalysis;
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, Limits};
use jarde_reader::model::{
    ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId,
    PhysicalVariant,
};
use jarde_reader::view::{
    DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, ModuleMode, MultiReleasePolicy,
    PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
};

use super::*;
use crate::artifact::ArtifactConfiguration;
use crate::facts::{MethodFacts, RecoveryFacts};
use crate::pass::SourceTarget;
use crate::report::{
    RecordPatternComponentInput, RecordPatternTargetInput, RecoveryRequest, SealedSelectorInput,
};
use crate::stop::StopReason;

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-ts-{prefix}-{}-{nonce}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("scratch dir created");
        Self(path)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn javac_tool() -> PathBuf {
    if let Some(path) = std::env::var_os("JARDE_JAVAC23")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return path;
    }
    for var in ["JARDE_TEST_JAVA_HOME", "JAVA_HOME"] {
        if let Some(home) = std::env::var_os(var) {
            let candidate = PathBuf::from(home).join("bin").join("javac");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("javac")
}

fn compile_java21_class_with_debug(
    prefix: &str,
    rel_java: &str,
    source: &str,
    rel_class: &str,
    debug_flag: &str,
) -> Vec<u8> {
    let dir = ScratchDir::new(prefix);
    let src_path = dir.0.join(rel_java);
    if let Some(parent) = src_path.parent() {
        fs::create_dir_all(parent).expect("parent dir created");
    }
    fs::write(&src_path, source).expect("source written");
    let output = Command::new(javac_tool())
        .args(["--release", "21", debug_flag, "-d"])
        .arg(&dir.0)
        .arg(&src_path)
        .output()
        .expect("javac starts");
    assert!(
        output.status.success(),
        "javac --release 21 failed for {rel_java}:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::read(dir.0.join(rel_class)).expect("compiled class readable")
}

fn compile_java21_class(prefix: &str, rel_java: &str, source: &str, rel_class: &str) -> Vec<u8> {
    compile_java21_class_with_debug(prefix, rel_java, source, rel_class, "-g")
}

fn full_budget() -> Budget {
    Budget::new(Limits {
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
    })
}

fn analyze_method(
    class: &[u8],
    name: &str,
    descriptor: &str,
    budget: &mut Budget,
) -> MethodIrAnalysis {
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), budget).unwrap();
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(class).to_hex().to_string()),
            length: class.len() as u64,
        },
        variant: PhysicalVariant::Base,
    };
    let method = PhysicalMethodId {
        owner: definition,
        name: JvmBytes(name.as_bytes().to_vec()),
        descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
    };
    let domain = LoadDomain {
        loader: jarde_reader::view::LoaderId("app".to_owned()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let environment = ResolutionEnvironment {
        runtime: RuntimeView {
            physical: PhysicalView {
                snapshot: snapshot.id().clone(),
                scope: PhysicalScope::SnapshotAll,
            },
            profile: RuntimeProfile {
                java_release: 21,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            load_domain: domain.clone(),
        },
        domains: vec![domain],
        providers: Vec::new(),
    };
    let request = MethodAnalysisRequest {
        environment,
        method,
        stages: AnalysisStage::ALL.to_vec(),
    };
    let analysis = analyze_method_ir(&[snapshot], &request, budget)
        .unwrap_or_else(|err| panic!("{name}{descriptor} analysis failed: {err:?}"));
    let ir = analysis.ir();
    assert!(ir.code().is_some(), "{name} has code");
    assert!(ir.canonical().is_some(), "{name} normalizes");
    assert!(ir.ssa().is_some(), "{name} has SSA");
    assert!(ir.frames().is_some(), "{name} has frames");
    analysis
}

fn rec(class_name: &str, components: &[(&str, &str)]) -> RecordPatternTargetInput {
    RecordPatternTargetInput {
        definition: None,
        class_name: JvmBytes(class_name.as_bytes().to_vec()),
        components: components
            .iter()
            .map(|(n, d)| RecordPatternComponentInput {
                name: JvmBytes(n.as_bytes().to_vec()),
                descriptor: JvmBytes(d.as_bytes().to_vec()),
            })
            .collect(),
    }
}

fn sealed(selector_class: &str, permitted: &[&str]) -> SealedSelectorInput {
    SealedSelectorInput {
        definition: None,
        selector_class: JvmBytes(selector_class.as_bytes().to_vec()),
        permitted_subtypes: permitted
            .iter()
            .map(|p| JvmBytes(p.as_bytes().to_vec()))
            .collect(),
    }
}

const POSITIVE_SUITE: &str = r#"
package bench;

public class RecordSwitchSuite {
    public record Pair(int a, String b) {}
    public record StrPair(String a, String b) {}
    public record Box(Pair p, int k) {}
    public record Outer(Box box, String tag) {}
    public record Dual(Pair left, Pair right) {}
    public record Wrap(Object v) {}
    public record MixPair(Object a, String b) {}
    public record Prims(byte b, char c, double d, float f, int i, long j, short s, boolean z) {}

    public sealed interface Shape permits Circle, Rect {}
    public record Circle(int r) implements Shape {}
    public record Rect(int w, int h) implements Shape {}

    public static String describe(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 -> s + ":" + x;
            case Pair(int x, String s) -> "neg:" + s + ":" + x;
            default -> "other";
        };
    }

    public static String singleRecord(Object o) {
        return switch (o) {
            case Pair(int x, String s) -> s + ":" + x;
            default -> "other";
        };
    }

    public static String acyclicRefRecord(Object o) {
        return switch (o) {
            case StrPair(String a, String b) -> a + ":" + b;
            default -> "other";
        };
    }

    public static String refGuarded(Object o) {
        return switch (o) {
            case StrPair(String a, String b) when a.length() > 1 -> "long:" + b;
            case StrPair(String a, String b) -> "short:" + a;
            default -> "other";
        };
    }

    public static String nestedRecord(Object o) {
        return switch (o) {
            case Box(Pair(int x, String s), int k) -> s + ":" + x + ":" + k;
            default -> "other";
        };
    }

    public static String factoredNested(Object o) {
        return switch (o) {
            case Box(Pair(int x, String s), int k) when x > 0 -> "pos:" + s + ":" + k;
            case Box(Pair(int x, String s), int k) -> "neg:" + s + ":" + k;
            default -> "other";
        };
    }

    public static String deepNested(Object o) {
        return switch (o) {
            case Outer(Box(Pair(int x, String s), int k), String tag) -> tag + ":" + s + ":" + x + ":" + k;
            default -> "other";
        };
    }

    public static String dualNested(Object o) {
        return switch (o) {
            case Dual(Pair(int a, String b), Pair(int c, String d)) -> b + d + (a + c);
            default -> "other";
        };
    }

    public static String wrapPair(Object o) {
        return switch (o) {
            case Wrap(Pair(int x, String s)) -> s + ":" + x;
            default -> "other";
        };
    }

    public static String wrapPairVar(Object o) {
        return switch (o) {
            case Wrap(Pair p) -> p.b();
            default -> "other";
        };
    }

    public static String boxPairVar(Object o) {
        return switch (o) {
            case Box(Pair p, int k) -> p.b() + ":" + k;
            default -> "other";
        };
    }

    public static int sealedExhaustive(Shape sh) {
        return switch (sh) {
            case Circle(int r) -> r;
            case Rect(int w, int h) -> w * h;
        };
    }

    public static int sealedExhaustiveGuarded(Shape sh) {
        return switch (sh) {
            case Circle(int r) when r > 0 -> r;
            case Circle(int r) -> -r;
            case Rect(int w, int h) -> w * h;
        };
    }

    public static int sealedMixed(Shape sh) {
        return switch (sh) {
            case Circle c -> c.r();
            case Rect(int w, int h) -> w * h;
        };
    }

    public static String mixed(Object o) {
        return switch (o) {
            case null -> "null";
            case String s -> "str:" + s;
            case Pair(int x, String s) when x > 0 -> "pos:" + s + ":" + x;
            case Pair(int x, String s) -> "neg:" + s + ":" + x;
            default -> "other";
        };
    }

    public static String subtypeComponent(Object o) {
        return switch (o) {
            case Wrap(String s) -> "S:" + s;
            case Wrap(Integer i) -> "I:" + i;
            case Wrap(Object x) -> "O:" + x;
            default -> "other";
        };
    }

    public static String factoredRefGuarded(Object o) {
        return switch (o) {
            case MixPair(String a, String b) when a.length() > 1 -> "long:" + b;
            case MixPair(String a, String b) -> "short:" + a;
            default -> "other";
        };
    }

    public static String guardedFallthrough(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 -> s + ":" + x;
            case Object other -> "obj:" + other;
        };
    }

    public static String recordGuardAndOr(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 && s.length() > 1 -> s;
            case Pair(int x, String s) when x < 0 || s.isEmpty() -> "alt";
            default -> "other";
        };
    }

    public static String pairPatternThenVar(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 -> s;
            case Pair p -> "p:" + p.a();
            default -> "other";
        };
    }

    public static int primsFactored(Object o) {
        return switch (o) {
            case Prims(byte b, char c, double d, float f, int i, long j, short s, boolean z) when z ->
                i + b + c + s + (int) j + (int) d + (int) f;
            case Prims(byte b, char c, double d, float f, int i, long j, short s, boolean z) -> -i;
            default -> 0;
        };
    }
}
"#;

fn suite_records() -> Vec<RecordPatternTargetInput> {
    vec![
        rec(
            "bench/RecordSwitchSuite$Pair",
            &[("a", "I"), ("b", "Ljava/lang/String;")],
        ),
        rec(
            "bench/RecordSwitchSuite$StrPair",
            &[("a", "Ljava/lang/String;"), ("b", "Ljava/lang/String;")],
        ),
        rec(
            "bench/RecordSwitchSuite$Box",
            &[("p", "Lbench/RecordSwitchSuite$Pair;"), ("k", "I")],
        ),
        rec(
            "bench/RecordSwitchSuite$Outer",
            &[
                ("box", "Lbench/RecordSwitchSuite$Box;"),
                ("tag", "Ljava/lang/String;"),
            ],
        ),
        rec(
            "bench/RecordSwitchSuite$Dual",
            &[
                ("left", "Lbench/RecordSwitchSuite$Pair;"),
                ("right", "Lbench/RecordSwitchSuite$Pair;"),
            ],
        ),
        rec(
            "bench/RecordSwitchSuite$Wrap",
            &[("v", "Ljava/lang/Object;")],
        ),
        rec(
            "bench/RecordSwitchSuite$MixPair",
            &[("a", "Ljava/lang/Object;"), ("b", "Ljava/lang/String;")],
        ),
        rec(
            "bench/RecordSwitchSuite$Prims",
            &[
                ("b", "B"),
                ("c", "C"),
                ("d", "D"),
                ("f", "F"),
                ("i", "I"),
                ("j", "J"),
                ("s", "S"),
                ("z", "Z"),
            ],
        ),
        rec("bench/RecordSwitchSuite$Circle", &[("r", "I")]),
        rec("bench/RecordSwitchSuite$Rect", &[("w", "I"), ("h", "I")]),
    ]
}

fn suite_sealed() -> Vec<SealedSelectorInput> {
    vec![sealed(
        "bench/RecordSwitchSuite$Shape",
        &[
            "bench/RecordSwitchSuite$Circle",
            "bench/RecordSwitchSuite$Rect",
        ],
    )]
}

#[test]
fn positive_javac21_record_pattern_decision_trees_are_proved_whole() {
    let class = compile_java21_class(
        "rec-positive",
        "bench/RecordSwitchSuite.java",
        POSITIVE_SUITE,
        "bench/RecordSwitchSuite.class",
    );
    let records = suite_records();
    let sealeds = suite_sealed();

    // 1. D1: factored guarded + unguarded Pair(int x, String s) + default.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "describe",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("D1 describe proved");
        let pat = proof.pattern().expect("PatternSwitchProof");
        assert_eq!(pat.arms.len(), 2);
        assert!(pat.arms[0].guard.is_some());
        assert!(pat.arms[1].guard.is_none());
        assert!(pat.default_arm.is_some());
        assert!(pat.has_cycle);
        assert!(pat.has_exception_handlers);
        assert_eq!(pat.synthetic_match_exception_handlers.len(), 1);
        assert!(pat.synthetic_default_match_exception_bci.is_none());
        for arm in &pat.arms {
            let ArmPatternProof::Record {
                class_name,
                components,
                ..
            } = &arm.pattern
            else {
                panic!("expected Record pattern: {:?}", arm.pattern);
            };
            assert_eq!(class_name.0, b"bench/RecordSwitchSuite$Pair");
            assert_eq!(components.len(), 2);
            assert!(
                matches!(&components[0], RecordComponentProof::Binding(b) if b.descriptor.0 == b"I")
            );
            assert!(
                matches!(&components[1], RecordComponentProof::Binding(b) if b.descriptor.0 == b"Ljava/lang/String;")
            );
        }
    }

    // 2. singleRecord: primitive tautology `iconst_1; ifeq` + temp-slot reuse.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "singleRecord",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("singleRecord proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 1);
        assert!(pat.arms[0].guard.is_none());
        assert!(pat.default_arm.is_some());
        assert!(pat.has_cycle);
        assert!(pat.has_exception_handlers);
    }

    // 3. acyclicRefRecord: 0 cycles, non-empty synthetic MatchException handlers.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "acyclicRefRecord",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("acyclicRefRecord proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 1);
        assert!(!pat.has_cycle, "StrPair(String, String) must be acyclic");
        assert!(pat.has_exception_handlers);
        assert!(
            proof.cyclic_blocks().is_some(),
            "pre-region must claim acyclic record switch with handlers"
        );
        assert!(pat.default_arm.is_some());
    }

    // 4. refGuarded: unfactored guarded + unguarded reference record arms.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "refGuarded",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("refGuarded proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 2);
        assert!(pat.arms[0].guard.is_some());
        assert!(pat.arms[1].guard.is_none());
        assert!(pat.default_arm.is_some());
    }

    // 5. nestedRecord: breadth-first `Box(Pair(int x, String s), int k)` preserves exact component order.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "nestedRecord",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("nestedRecord proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 1);
        let ArmPatternProof::Record {
            class_name,
            components,
            ..
        } = &pat.arms[0].pattern
        else {
            panic!("expected Box record");
        };
        assert_eq!(class_name.0, b"bench/RecordSwitchSuite$Box");
        assert_eq!(components.len(), 2);
        let RecordComponentProof::Record {
            class_name: inner_cls,
            components: inner_comps,
            ..
        } = &components[0]
        else {
            panic!(
                "expected nested Pair record at component 0: {:?}",
                components[0]
            );
        };
        assert_eq!(inner_cls.0, b"bench/RecordSwitchSuite$Pair");
        assert_eq!(inner_comps.len(), 2);
        assert!(
            matches!(&inner_comps[0], RecordComponentProof::Binding(b) if b.descriptor.0 == b"I")
        );
        assert!(
            matches!(&inner_comps[1], RecordComponentProof::Binding(b) if b.descriptor.0 == b"Ljava/lang/String;")
        );
        assert!(
            matches!(&components[1], RecordComponentProof::Binding(b) if b.descriptor.0 == b"I")
        );
    }

    // 6. factoredNested, deepNested, dualNested, wrapPair, wrapPairVar, boxPairVar.
    for (method, expected_arms) in [
        ("factoredNested", 2usize),
        ("deepNested", 1),
        ("dualNested", 1),
        ("wrapPair", 1),
        ("wrapPairVar", 1),
        ("boxPairVar", 1),
        ("factoredRefGuarded", 2),
        ("recordGuardAndOr", 2),
        ("pairPatternThenVar", 2),
    ] {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            method,
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .unwrap_or_else(|| panic!("{method} should be proved"));
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), expected_arms, "{method} arm count");
        assert!(pat.default_arm.is_some(), "{method} has default");
    }

    // Verify `wrapPairVar` bound `Pair p` as leaf Binding (NOT deconstructed), while `wrapPair`
    // deconstructed `Pair(int x, String s)` as nested Record!
    {
        let mut b = full_budget();
        let a_var = analyze_method(
            &class,
            "wrapPairVar",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let p_var = prove_record_pattern_switch_body(a_var.ir(), &records, &[], &mut b)
            .unwrap()
            .unwrap();
        let ArmPatternProof::Record { components, .. } = &p_var.pattern().unwrap().arms[0].pattern
        else {
            panic!("Wrap");
        };
        assert!(matches!(
            &components[0],
            RecordComponentProof::Binding(bind) if bind.descriptor.0 == b"Lbench/RecordSwitchSuite$Pair;"
        ));
    }

    // 7. sealedExhaustive, sealedExhaustiveGuarded, sealedMixed: non-Object selector + omitted default.
    for (method, expected_arms) in [
        ("sealedExhaustive", 2usize),
        ("sealedExhaustiveGuarded", 3),
        ("sealedMixed", 2),
    ] {
        let mut b = full_budget();
        let analysis = analyze_method(&class, method, "(Lbench/RecordSwitchSuite$Shape;)I", &mut b);
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &sealeds, &mut b)
            .unwrap()
            .unwrap_or_else(|| panic!("{method} should be proved with SealedSelectorInput"));
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.selector_class.0, b"bench/RecordSwitchSuite$Shape");
        assert_eq!(pat.arms.len(), expected_arms, "{method} arm count");
        assert!(
            pat.default_arm.is_none(),
            "{method} omits synthetic default"
        );
        assert!(
            pat.synthetic_default_match_exception_bci.is_some(),
            "{method} records omitted MatchException(null, null) BCI"
        );
    }

    // 8. mixed: `case null`, `case String s`, factored `Pair(...)` guarded & unguarded, `default`.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "mixed",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("mixed proved");
        let pat = proof.pattern().unwrap();
        assert!(pat.null_arm.is_some());
        assert_eq!(pat.null_arm_before_index, Some(0));
        assert_eq!(pat.arms.len(), 3);
        assert!(
            matches!(&pat.arms[0].pattern, ArmPatternProof::Type { label, .. } if label.0 == b"java/lang/String")
        );
        assert!(
            matches!(&pat.arms[1].pattern, ArmPatternProof::Record { class_name, .. } if class_name.0 == b"bench/RecordSwitchSuite$Pair")
        );
        assert!(pat.arms[1].guard.is_some());
        assert!(
            matches!(&pat.arms[2].pattern, ArmPatternProof::Record { class_name, .. } if class_name.0 == b"bench/RecordSwitchSuite$Pair")
        );
        assert!(pat.arms[2].guard.is_none());
        assert!(pat.default_arm.is_some());
    }

    // 9. subtypeComponent: factored `Wrap(String s)` / `Wrap(Integer i)` + outer `Wrap(Object x)` + `default`.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "subtypeComponent",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("subtypeComponent proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 3);
        let descs: Vec<&[u8]> = pat
            .arms
            .iter()
            .map(|arm| match &arm.pattern {
                ArmPatternProof::Record { components, .. } => match &components[0] {
                    RecordComponentProof::Binding(b) => b.descriptor.0.as_slice(),
                    other => panic!("expected leaf binding: {other:?}"),
                },
                other => panic!("expected Wrap record: {other:?}"),
            })
            .collect();
        assert_eq!(
            descs,
            vec![
                b"Ljava/lang/String;".as_slice(),
                b"Ljava/lang/Integer;".as_slice(),
                b"Ljava/lang/Object;".as_slice(),
            ]
        );
        assert!(pat.default_arm.is_some());
    }

    // 10. guardedFallthrough: `case Pair(...) when x > 0` + `case Object other` (no default).
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &class,
            "guardedFallthrough",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("guardedFallthrough proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 2);
        assert!(matches!(
            &pat.arms[0].pattern,
            ArmPatternProof::Record { .. }
        ));
        assert!(pat.arms[0].guard.is_some());
        assert!(matches!(
            &pat.arms[1].pattern,
            ArmPatternProof::Type { label, checkcast_bci: None, .. } if label.0 == b"java/lang/Object"
        ));
        assert!(pat.default_arm.is_none());
        assert!(pat.synthetic_default_match_exception_bci.is_none());
    }

    // 11. primsFactored: all 8 primitive types (including 2-slot long & double + Byte.valueOf/byteValue).
    {
        let mut b = full_budget();
        let analysis = analyze_method(&class, "primsFactored", "(Ljava/lang/Object;)I", &mut b);
        let proof = prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
            .unwrap()
            .expect("primsFactored proved");
        let pat = proof.pattern().unwrap();
        assert_eq!(pat.arms.len(), 2);
        let ArmPatternProof::Record { components, .. } = &pat.arms[0].pattern else {
            panic!("Prims");
        };
        assert_eq!(components.len(), 8);
    }

    // 12. Verify `-g:none` (no LocalVariableTable / LineNumberTable, matching real oracle JARs).
    {
        let stripped = compile_java21_class_with_debug(
            "rec-positive-nog",
            "bench/RecordSwitchSuite.java",
            POSITIVE_SUITE,
            "bench/RecordSwitchSuite.class",
            "-g:none",
        );
        for (method, desc, sealed_in) in [
            (
                "describe",
                "(Ljava/lang/Object;)Ljava/lang/String;",
                &[][..],
            ),
            (
                "nestedRecord",
                "(Ljava/lang/Object;)Ljava/lang/String;",
                &[][..],
            ),
            (
                "acyclicRefRecord",
                "(Ljava/lang/Object;)Ljava/lang/String;",
                &[][..],
            ),
            (
                "sealedExhaustive",
                "(Lbench/RecordSwitchSuite$Shape;)I",
                sealeds.as_slice(),
            ),
        ] {
            let mut b = full_budget();
            let analysis = analyze_method(&stripped, method, desc, &mut b);
            assert!(
                prove_record_pattern_switch_body(analysis.ir(), &records, sealed_in, &mut b)
                    .unwrap()
                    .is_some(),
                "-g:none {method} must be proved without debug metadata"
            );
        }
    }
}

/// All 5 required negative counterexamples:
/// 1. Non-accessor call inside try range (both widened try range AND real try wrapping helper call)
/// 2. Custom `catch (Throwable)` with side effect / logging
/// 3. Custom `MatchException("literal", t)` (and wrong cause `null`)
/// 4. Out-of-order / wrong component accessor call (mismatched `RecordPatternTargetInput`)
/// 5. `MatchException(null, null)` default WITHOUT matching exhaustive `SealedSelectorInput`.
#[test]
fn all_five_negative_counterexamples_are_strictly_refused() {
    let pos_class = compile_java21_class(
        "rec-neg-base",
        "bench/RecordSwitchSuite.java",
        POSITIVE_SUITE,
        "bench/RecordSwitchSuite.class",
    );
    let records = suite_records();

    // Negative 1a: Widened try range on `singleRecord` (covers `Pair.a()` + next instruction,
    // violating exact 1-instruction accessor range). Derive the real `[start_pc, end_pc,
    // handler_pc]` bytes from the compiled method's exception table so the mutation stays
    // compiler-version-independent across javac 21–27.
    {
        let mut base_budget = full_budget();
        let base_analysis = analyze_method(
            &pos_class,
            "singleRecord",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut base_budget,
        );
        let code = base_analysis
            .ir()
            .code()
            .expect("singleRecord has Code attribute");
        let first_handler = code
            .exception_handlers
            .first()
            .expect("singleRecord exception table entry present");
        let next_end = code
            .instructions
            .iter()
            .find(|ins| ins.bci == first_handler.end_bci)
            .map(|ins| ins.bci + ins.width)
            .expect("instruction following first handler end_bci present");
        let start_be = (first_handler.start_bci as u16).to_be_bytes();
        let end_be = (first_handler.end_bci as u16).to_be_bytes();
        let handler_be = (first_handler.handler_bci as u16).to_be_bytes();
        let needle = [
            start_be[0],
            start_be[1],
            end_be[0],
            end_be[1],
            handler_be[0],
            handler_be[1],
        ];
        let mut mutated = pos_class.clone();
        let at = mutated
            .windows(needle.len())
            .position(|w| w == needle)
            .expect("singleRecord exception table entry bytes present");
        let widened_end = (next_end as u16).to_be_bytes();
        mutated[at + 2] = widened_end[0];
        mutated[at + 3] = widened_end[1];
        let mut b = full_budget();
        let analysis = analyze_method(
            &mutated,
            "singleRecord",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
                .unwrap()
                .is_none(),
            "widened >1-instruction try range must be refused"
        );
    }

    // Negative 1b, 2, 3, 5e via real javac --release 21 negative sources.
    const NEGATIVE_SUITE: &str = r#"
package bench;

public class NegativeRecordSwitch {
    public record Pair(int a, String b) {}
    public static int sideEffect;

    static int helper() {
        return sideEffect++;
    }

    // Negative 1b: non-accessor call inside try range beside accessor.
    public static String nonAccessorInTry(Object o) {
        return switch (o) {
            case Pair p -> {
                try {
                    int x = p.a();
                    int y = helper();
                    yield p.b() + ":" + (x + y);
                } catch (Throwable t) {
                    throw new MatchException(t.toString(), t);
                }
            }
            default -> "other";
        };
    }

    // Negative 2: custom catch(Throwable) with side effect / logging.
    public static String catchWithSideEffect(Object o) {
        return switch (o) {
            case Pair p -> {
                int x;
                try {
                    x = p.a();
                } catch (Throwable t) {
                    sideEffect++;
                    throw new MatchException(t.toString(), t);
                }
                yield p.b() + ":" + x;
            }
            default -> "other";
        };
    }

    // Negative 3a: custom MatchException("literal", t) instead of t.toString().
    public static String customMatchMessage(Object o) {
        return switch (o) {
            case Pair p -> {
                int x;
                try {
                    x = p.a();
                } catch (Throwable t) {
                    throw new MatchException("custom-msg", t);
                }
                yield p.b() + ":" + x;
            }
            default -> "other";
        };
    }

    // Negative 3b: MatchException(t.toString(), null) — wrong cause (not t).
    public static String wrongMatchCause(Object o) {
        return switch (o) {
            case Pair p -> {
                int x;
                try {
                    x = p.a();
                } catch (Throwable t) {
                    throw new MatchException(t.toString(), null);
                }
                yield p.b() + ":" + x;
            }
            default -> "other";
        };
    }

    // Negative 5e: default -> throw new MatchException(null, null) on non-sealed Object selector.
    public static String unsealedMatchExceptionDefault(Object o) {
        return switch (o) {
            case Pair(int x, String s) -> s + ":" + x;
            default -> throw new MatchException(null, null);
        };
    }

    public sealed interface Shape permits Circle, Rect {}
    public record Circle(int r) implements Shape {}
    public record Rect(int w, int h) implements Shape {}

    // Negative 5f: sealed selector with ONLY a guarded Circle arm + explicit MatchException(null, null) default.
    // Even with a matching SealedSelectorInput, Circle is NOT unconditionally covered, so default MUST NOT be omitted!
    public static int sealedGuardedExplicitMatchDefault(Shape sh) {
        return switch (sh) {
            case Circle(int r) when r > 0 -> r;
            case Rect(int w, int h) -> w * h;
            default -> throw new MatchException(null, null);
        };
    }
}
"#;
    let neg_class = compile_java21_class(
        "rec-neg-src",
        "bench/NegativeRecordSwitch.java",
        NEGATIVE_SUITE,
        "bench/NegativeRecordSwitch.class",
    );
    let neg_records = vec![
        rec(
            "bench/NegativeRecordSwitch$Pair",
            &[("a", "I"), ("b", "Ljava/lang/String;")],
        ),
        rec("bench/NegativeRecordSwitch$Circle", &[("r", "I")]),
        rec("bench/NegativeRecordSwitch$Rect", &[("w", "I"), ("h", "I")]),
    ];
    let neg_sealed = vec![sealed(
        "bench/NegativeRecordSwitch$Shape",
        &[
            "bench/NegativeRecordSwitch$Circle",
            "bench/NegativeRecordSwitch$Rect",
        ],
    )];

    for method in [
        "nonAccessorInTry",
        "catchWithSideEffect",
        "customMatchMessage",
        "wrongMatchCause",
        "unsealedMatchExceptionDefault",
    ] {
        let mut b = full_budget();
        let analysis = analyze_method(
            &neg_class,
            method,
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &neg_records, &[], &mut b)
                .unwrap()
                .is_none(),
            "negative case {method} must be strictly refused"
        );
    }

    // Negative 5f: guarded permitted subtype does NOT unconditionally cover Circle.
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &neg_class,
            "sealedGuardedExplicitMatchDefault",
            "(Lbench/NegativeRecordSwitch$Shape;)I",
            &mut b,
        );
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &neg_records, &neg_sealed, &mut b)
                .unwrap()
                .is_none(),
            "guarded-only permitted subtype must NOT allow omitting MatchException(null, null) default"
        );
    }

    // Negative 3c: Direct bytecode mutation on `singleRecord`'s synthetic handler — identical
    // switch & try ranges, ONLY replacing cause `aload_1` (0x2b) with `aconst_null` (0x01)
    // right before `invokespecial MatchException.<init>(String, Throwable)`.
    {
        let mut mutated = pos_class.clone();
        // Exact tail of `singleRecord` handler:
        //   95: astore_1 (0x4c), 96: new #46 (0xbb ..), 99: dup (0x59), 100: aload_1 (0x2b),
        //  101: invokevirtual #48 (0xb6 ..), 104: aload_1 (0x2b), 105: invokespecial #51 (0xb7 ..), 108: athrow (0xbf)
        let pos = mutated
            .windows(14)
            .position(|w| {
                w[0] == 0x4c
                    && w[1] == 0xbb
                    && w[4] == 0x59
                    && w[5] == 0x2b
                    && w[6] == 0xb6
                    && w[9] == 0x2b
                    && w[10] == 0xb7
                    && w[13] == 0xbf
            })
            .expect("synthetic MatchException handler sequence present in class");
        // Mutate every occurrence (all methods in PositiveSuite share identical 14-byte handler shape;
        // mutating `singleRecord`'s occurrence specifically is even cleaner via second match).
        let matches: Vec<usize> = mutated
            .windows(14)
            .enumerate()
            .filter_map(|(idx, w)| {
                (w[0] == 0x4c
                    && w[1] == 0xbb
                    && w[4] == 0x59
                    && w[5] == 0x2b
                    && w[6] == 0xb6
                    && w[9] == 0x2b
                    && w[10] == 0xb7
                    && w[13] == 0xbf)
                    .then_some(idx)
            })
            .collect();
        assert!(matches.len() >= 2 && pos == matches[0]);
        for idx in matches {
            mutated[idx + 9] = 0x01; // replace cause `aload_1` with `aconst_null`
        }
        let mut b = full_budget();
        let analysis = analyze_method(
            &mutated,
            "singleRecord",
            "(Ljava/lang/Object;)Ljava/lang/String;",
            &mut b,
        );
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
                .unwrap()
                .is_none(),
            "synthetic handler passing null instead of caught Throwable as cause must be refused"
        );
    }

    // Negative 4: Out-of-order / wrong component accessor call (declared component order reversed
    // or wrong component name/descriptor compared to bytecode).
    {
        let reversed_pair = vec![rec(
            "bench/RecordSwitchSuite$Pair",
            &[("b", "Ljava/lang/String;"), ("a", "I")],
        )];
        let wrong_name_pair = vec![rec(
            "bench/RecordSwitchSuite$Pair",
            &[("x", "I"), ("b", "Ljava/lang/String;")],
        )];
        for (label, bad_records) in [
            ("reversed component order", &reversed_pair),
            ("wrong component accessor name", &wrong_name_pair),
        ] {
            let mut b = full_budget();
            let analysis = analyze_method(
                &pos_class,
                "singleRecord",
                "(Ljava/lang/Object;)Ljava/lang/String;",
                &mut b,
            );
            assert!(
                prove_record_pattern_switch_body(analysis.ir(), bad_records, &[], &mut b)
                    .unwrap()
                    .is_none(),
                "negative 4 ({label}) must be refused"
            );
        }
    }

    // Negative 5a-d: `sealedExhaustive` WITHOUT matching exhaustive `SealedSelectorInput` MUST NOT
    // omit `default`!
    {
        let mut b = full_budget();
        let analysis = analyze_method(
            &pos_class,
            "sealedExhaustive",
            "(Lbench/RecordSwitchSuite$Shape;)I",
            &mut b,
        );
        // 5a: No SealedSelectorInput at all.
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &records, &[], &mut b)
                .unwrap()
                .is_none(),
            "MatchException(null, null) without SealedSelectorInput must be refused"
        );
        // 5b: Incomplete coverage (extra permitted subtype `Triangle` not covered by arms).
        let incomplete_sealed = vec![sealed(
            "bench/RecordSwitchSuite$Shape",
            &[
                "bench/RecordSwitchSuite$Circle",
                "bench/RecordSwitchSuite$Rect",
                "bench/RecordSwitchSuite$Triangle",
            ],
        )];
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &records, &incomplete_sealed, &mut b)
                .unwrap()
                .is_none(),
            "MatchException(null, null) with uncovered permitted subtype must be refused"
        );
        // 5c: Wrong selector class in SealedSelectorInput.
        let wrong_selector = vec![sealed(
            "bench/RecordSwitchSuite$OtherShape",
            &[
                "bench/RecordSwitchSuite$Circle",
                "bench/RecordSwitchSuite$Rect",
            ],
        )];
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &records, &wrong_selector, &mut b)
                .unwrap()
                .is_none(),
            "MatchException(null, null) with mismatched sealed selector class must be refused"
        );
        // 5d: Empty permitted_subtypes list.
        let empty_permitted = vec![sealed("bench/RecordSwitchSuite$Shape", &[])];
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &records, &empty_permitted, &mut b)
                .unwrap()
                .is_none(),
            "MatchException(null, null) with empty permitted_subtypes must be refused"
        );
    }
}

#[test]
fn record_pattern_proof_respects_budget_and_cancellation() {
    let class = compile_java21_class(
        "rec-budget",
        "bench/RecordSwitchSuite.java",
        POSITIVE_SUITE,
        "bench/RecordSwitchSuite.class",
    );
    let records = suite_records();
    let mut b = full_budget();
    let analysis = analyze_method(
        &class,
        "describe",
        "(Ljava/lang/Object;)Ljava/lang/String;",
        &mut b,
    );
    let ir = analysis.ir();

    // Cancelled token stops cleanly with `StopReason::Cancelled`.
    let mut cancelled = full_budget();
    cancelled.cancellation_token().cancel();
    assert_eq!(
        prove_record_pattern_switch_body(ir, &records, &[], &mut cancelled),
        Err(StopReason::Cancelled { at: Some(0) })
    );

    // Exhausted AnalysisSteps budget stops cleanly with `StopReason::Budget`.
    let mut exhausted = Budget::new(Limits {
        elapsed_millis: u64::MAX,
        ..Limits::default()
    });
    assert!(matches!(
        prove_record_pattern_switch_body(ir, &records, &[], &mut exhausted),
        Err(StopReason::Budget { .. })
    ));
}

#[test]
fn artifact_configuration_v12_digests_record_targets_and_sealed_selectors_deterministically() {
    let class = compile_java21_class(
        "rec-digest",
        "bench/RecordSwitchSuite.java",
        POSITIVE_SUITE,
        "bench/RecordSwitchSuite.class",
    );
    let mut b = full_budget();
    let analysis = analyze_method(
        &class,
        "describe",
        "(Ljava/lang/Object;)Ljava/lang/String;",
        &mut b,
    );
    let ir = analysis.ir();
    let facts = RecoveryFacts::new(MethodFacts::new(
        "describe",
        "(Ljava/lang/Object;)Ljava/lang/String;",
        1,
    ));
    let runtime = RuntimeProfile {
        java_release: 21,
        multi_release: MultiReleasePolicy::Disabled,
        layout: LayoutMode::Generic,
    };

    let base_req = RecoveryRequest::new(ir, &facts, SourceTarget::JAVA_21, runtime.clone());
    let cfg_empty_a = ArtifactConfiguration::of(&base_req, false, &mut full_budget()).unwrap();
    let cfg_empty_b = ArtifactConfiguration::of(&base_req, false, &mut full_budget()).unwrap();
    assert_eq!(cfg_empty_a.inputs_digest, cfg_empty_b.inputs_digest);

    let recs = vec![rec(
        "bench/RecordSwitchSuite$Pair",
        &[("a", "I"), ("b", "Ljava/lang/String;")],
    )];
    let req_with_rec = base_req.clone().with_record_pattern_targets(&recs);
    let cfg_with_rec = ArtifactConfiguration::of(&req_with_rec, false, &mut full_budget()).unwrap();
    assert_ne!(cfg_empty_a.inputs_digest, cfg_with_rec.inputs_digest);

    let sealeds = suite_sealed();
    let req_with_sealed = base_req.clone().with_sealed_selectors(&sealeds);
    let cfg_with_sealed =
        ArtifactConfiguration::of(&req_with_sealed, false, &mut full_budget()).unwrap();
    assert_ne!(cfg_empty_a.inputs_digest, cfg_with_sealed.inputs_digest);
    assert_ne!(cfg_with_rec.inputs_digest, cfg_with_sealed.inputs_digest);
}

/// Rewrites one method's inner `tableswitch` (`low = -1, high = 1`, with `default = outer_restart`)
/// into a same-size `lookupswitch` folding arm 1 into `default_target` (`!default_is_outer_restart`),
/// deletes the now-unreachable 5-byte `iconst_1; istore_2; goto outer_head` block, shifts downstream
/// branch offsets / exception handler targets by `-5`, and strips `Code` sub-attributes (so frames
/// are derived purely from bytecode).
fn fold_inner_arm1_into_default_and_drop_outer_restart(
    class_bytes: &[u8],
    method_name: &str,
    method_descriptor: &str,
) -> Vec<u8> {
    use jarde_reader::classfile::{class_facts, method_code_facts};

    let mut b = full_budget();
    let facts = class_facts(class_bytes, &mut b).expect("class_facts");
    let header = facts
        .methods
        .iter()
        .find(|m| {
            m.name.raw().0 == method_name.as_bytes()
                && m.descriptor.raw().0 == method_descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("method {method_name}{method_descriptor} not found"));
    let code_attr = header
        .attributes
        .iter()
        .find(|a| a.name.raw().0 == b"Code")
        .expect("Code attribute");
    let code = method_code_facts(class_bytes, header, &mut b).expect("method_code_facts");

    // Locate the inner `tableswitch` (opcode 0xaa) with `low = -1, high = 1`.
    let code_content_start = code_attr.content_span.start as usize;
    let code_bytes_start = code_content_start + 8; // max_stack(2) + max_locals(2) + code_length(4)
    let code_len = u32::from_be_bytes(
        class_bytes[code_content_start + 4..code_content_start + 8]
            .try_into()
            .unwrap(),
    ) as usize;
    let mut bytecode = class_bytes[code_bytes_start..code_bytes_start + code_len].to_vec();

    let inner_sw_bci = code
        .instructions
        .iter()
        .find(|ins| ins.opcode == 0xaa)
        .expect("inner tableswitch present")
        .bci as usize;
    let pad = (4 - ((inner_sw_bci + 1) % 4)) % 4;
    let base = inner_sw_bci + 1 + pad;
    let read_i32 = |buf: &[u8], off: usize| -> i32 {
        i32::from_be_bytes(buf[off..off + 4].try_into().unwrap())
    };
    let outer_restart_bci = (inner_sw_bci as i32 + read_i32(&bytecode, base)) as usize;
    let low = read_i32(&bytecode, base + 4);
    let high = read_i32(&bytecode, base + 8);
    assert_eq!((low, high), (-1, 1), "expected inner tableswitch -1..1");
    let arm0_rel = read_i32(&bytecode, base + 16);
    let arm1_rel = read_i32(&bytecode, base + 20);
    let arm1_bci = (inner_sw_bci as i32 + arm1_rel) as usize;
    assert_ne!(arm1_bci, outer_restart_bci);

    // Replace `tableswitch (-1..1)` (1 + pad + 24 bytes) with exact-same-size `lookupswitch`
    // (1 + pad + 4 default + 4 npairs(=2) + 2*8 pairs = 1 + pad + 24 bytes):
    //   default -> arm1, -1 -> arm1, 0 -> arm0
    bytecode[inner_sw_bci] = 0xab; // lookupswitch
    bytecode[base..base + 4].copy_from_slice(&arm1_rel.to_be_bytes());
    bytecode[base + 4..base + 8].copy_from_slice(&2i32.to_be_bytes());
    bytecode[base + 8..base + 12].copy_from_slice(&(-1i32).to_be_bytes());
    bytecode[base + 12..base + 16].copy_from_slice(&arm1_rel.to_be_bytes());
    bytecode[base + 16..base + 20].copy_from_slice(&0i32.to_be_bytes());
    bytecode[base + 20..base + 24].copy_from_slice(&arm0_rel.to_be_bytes());

    // Verify `outer_restart_bci..outer_restart_bci + 5` is `iconst_1 (0x04); istore_2 (0x3d); goto (0xa7 ..)`.
    assert_eq!(
        &bytecode[outer_restart_bci..outer_restart_bci + 3],
        &[0x04, 0x3d, 0xa7],
        "expected 5-byte outer restart block at BCI {outer_restart_bci}"
    );
    const DROP_LEN: usize = 5;

    // Shift all branch offsets in instructions before `outer_restart_bci` that target > `outer_restart_bci`.
    for ins in &code.instructions {
        let bci = ins.bci as usize;
        if bci >= outer_restart_bci {
            continue;
        }
        match ins.opcode {
            0xa7 => {
                // goto (2-byte signed offset)
                let rel = i16::from_be_bytes([bytecode[bci + 1], bytecode[bci + 2]]) as i32;
                let target = (bci as i32 + rel) as usize;
                if target > outer_restart_bci {
                    let new_rel = (rel - DROP_LEN as i32) as i16;
                    bytecode[bci + 1..bci + 3].copy_from_slice(&new_rel.to_be_bytes());
                }
            }
            0xab if bci != inner_sw_bci => {
                // outer lookupswitch
                let sw_pad = (4 - ((bci + 1) % 4)) % 4;
                let sw_base = bci + 1 + sw_pad;
                let def_rel = read_i32(&bytecode, sw_base);
                if (bci as i32 + def_rel) as usize > outer_restart_bci {
                    bytecode[sw_base..sw_base + 4]
                        .copy_from_slice(&(def_rel - DROP_LEN as i32).to_be_bytes());
                }
                let npairs = read_i32(&bytecode, sw_base + 4) as usize;
                for i in 0..npairs {
                    let off = sw_base + 8 + i * 8 + 4;
                    let rel = read_i32(&bytecode, off);
                    if (bci as i32 + rel) as usize > outer_restart_bci {
                        bytecode[off..off + 4]
                            .copy_from_slice(&(rel - DROP_LEN as i32).to_be_bytes());
                    }
                }
            }
            _ => {}
        }
    }

    // Splice out the 5-byte outer restart block.
    bytecode.drain(outer_restart_bci..outer_restart_bci + DROP_LEN);

    // Rebuild exception table with adjusted PCs (anything > outer_restart_bci shifts by -5).
    let exc_table_start = code_bytes_start + code_len;
    let exc_count = u16::from_be_bytes([
        class_bytes[exc_table_start],
        class_bytes[exc_table_start + 1],
    ]) as usize;
    let mut new_exc = Vec::with_capacity(2 + exc_count * 8);
    new_exc.extend_from_slice(&(exc_count as u16).to_be_bytes());
    for i in 0..exc_count {
        let row = exc_table_start + 2 + i * 8;
        let shift_pc = |raw: u16| -> u16 {
            if (raw as usize) > outer_restart_bci {
                raw - DROP_LEN as u16
            } else {
                raw
            }
        };
        let start_pc = shift_pc(u16::from_be_bytes([class_bytes[row], class_bytes[row + 1]]));
        let end_pc = shift_pc(u16::from_be_bytes([
            class_bytes[row + 2],
            class_bytes[row + 3],
        ]));
        let handler_pc = shift_pc(u16::from_be_bytes([
            class_bytes[row + 4],
            class_bytes[row + 5],
        ]));
        let catch_type = u16::from_be_bytes([class_bytes[row + 6], class_bytes[row + 7]]);
        new_exc.extend_from_slice(&start_pc.to_be_bytes());
        new_exc.extend_from_slice(&end_pc.to_be_bytes());
        new_exc.extend_from_slice(&handler_pc.to_be_bytes());
        new_exc.extend_from_slice(&catch_type.to_be_bytes());
    }

    // Assemble replacement `Code` attribute content (0 sub-attributes so StackMapTable isn't stale).
    let mut new_code_content = Vec::new();
    new_code_content.extend_from_slice(&class_bytes[code_content_start..code_content_start + 4]); // max_stack, max_locals
    new_code_content.extend_from_slice(&(bytecode.len() as u32).to_be_bytes());
    new_code_content.extend_from_slice(&bytecode);
    new_code_content.extend_from_slice(&new_exc);
    new_code_content.extend_from_slice(&0u16.to_be_bytes()); // attributes_count = 0

    let attr_span_start = code_attr.span.start as usize;
    let attr_span_end = attr_span_start + code_attr.span.length as usize;
    let mut out = Vec::with_capacity(class_bytes.len());
    out.extend_from_slice(&class_bytes[..attr_span_start + 2]); // keep attribute_name_index
    out.extend_from_slice(&(new_code_content.len() as u32).to_be_bytes());
    out.extend_from_slice(&new_code_content);
    out.extend_from_slice(&class_bytes[attr_span_end..]);
    out
}

#[test]
fn inner_factored_switch_folded_default_rejects_narrowing_nested_record_and_restarting_guard() {
    const INNER_FOLDED_DEFAULT_SRC: &str = r#"package bench;

public class InnerFoldedDefaultNegative {
    public record Wrap(Object v) {}
    public record Pair(int a, String b) {}
    public record StrPair(String x, String y) {}

    // Positive control: guarded arm 0 + UNGUARDED arm 1 on primitive component.
    // Folding arm 1 into `default_target` (`!default_is_outer_restart`) is sound because arm 1
    // has no guard restart and unboxes the declared `int` component.
    public static String controlUnguardedPrimDefault(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 -> "pos:" + s;
            case Pair(int x, String s) -> "neg:" + s;
            default -> "other";
        };
    }

    // Counterexample 1: guarded arm 1 on primitive component restarts `inner_dispatch` with
    // `next_key == arg_count` -> when folded into `default_target`, loops infinitely!
    public static String guardedPrimRestartDefault(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 -> "pos:" + s;
            case Pair(int x, String s) when x < 0 -> "neg:" + s;
            default -> "other";
        };
    }

    // Counterexample 2: narrowed subtype (`Integer` on `Object` component) at folded `default_target`.
    public static String narrowedRefDefault(Object o) {
        return switch (o) {
            case Wrap(String s) -> "s:" + s;
            case Wrap(Integer n) -> "i:" + n;
            default -> "other";
        };
    }

    // Counterexample 3: acyclic nested `Record` deconstruction (`StrPair(String x, String y)`,
    // zero inner restarts) at folded `default_target`.
    public static String nestedRecordDefaultOnObject(Object o) {
        return switch (o) {
            case Wrap(String s) -> "s:" + s;
            case Wrap(StrPair(String x, String y)) -> "p:" + x + ":" + y;
            default -> "other";
        };
    }

    // Counterexample 4: guarded reference arm 1 restarting `inner_dispatch` with
    // `next_key == arg_count` at folded `default_target`.
    public static String guardedRefRestartDefault(Object o) {
        return switch (o) {
            case Wrap(String s) when s.isEmpty() -> "empty";
            case Wrap(Integer n) when n > 0 -> "pos:" + n;
            default -> "other";
        };
    }
}
"#;

    let base_class = compile_java21_class(
        "rec-inner-folded-default",
        "bench/InnerFoldedDefaultNegative.java",
        INNER_FOLDED_DEFAULT_SRC,
        "bench/InnerFoldedDefaultNegative.class",
    );
    let recs = vec![
        rec(
            "bench/InnerFoldedDefaultNegative$Wrap",
            &[("v", "Ljava/lang/Object;")],
        ),
        rec(
            "bench/InnerFoldedDefaultNegative$Pair",
            &[("a", "I"), ("b", "Ljava/lang/String;")],
        ),
        rec(
            "bench/InnerFoldedDefaultNegative$StrPair",
            &[("x", "Ljava/lang/String;"), ("y", "Ljava/lang/String;")],
        ),
    ];
    let desc = "(Ljava/lang/Object;)Ljava/lang/String;";

    // Discriminating control: unguarded primitive arm 1 folded into `default_target` STILL proves!
    {
        let patched = fold_inner_arm1_into_default_and_drop_outer_restart(
            &base_class,
            "controlUnguardedPrimDefault",
            desc,
        );
        let mut b = full_budget();
        let analysis = analyze_method(&patched, "controlUnguardedPrimDefault", desc, &mut b);
        let proof = prove_record_pattern_switch_body(analysis.ir(), &recs, &[], &mut b)
            .expect("control proof runs")
            .expect("discriminating control with sound unguarded folded default must prove");
        assert_eq!(proof.pattern().unwrap().arms.len(), 2);
    }

    // All 4 real javac 21 bases prove BEFORE mutation, and MUST be strictly refused AFTER
    // folding arm 1 into `default_target` (`!default_is_outer_restart`)!
    for (method, reason) in [
        (
            "guardedPrimRestartDefault",
            "folded primitive default arm restarting inner switch with next_key == arg_count",
        ),
        (
            "narrowedRefDefault",
            "folded reference default arm narrowing Object component to Integer",
        ),
        (
            "nestedRecordDefaultOnObject",
            "folded reference default arm performing nested Record deconstruction",
        ),
        (
            "guardedRefRestartDefault",
            "folded reference default arm restarting inner switch with next_key == arg_count",
        ),
    ] {
        // Confirm unmodified bytecode is valid & proved first (proving only our fold causes refusal).
        {
            let mut b = full_budget();
            let analysis = analyze_method(&base_class, method, desc, &mut b);
            assert!(
                prove_record_pattern_switch_body(analysis.ir(), &recs, &[], &mut b)
                    .unwrap()
                    .is_some(),
                "unmodified {method} must prove before folded-default mutation"
            );
        }
        // Mutate inner switch arm 1 into `default_target` (`!default_is_outer_restart`) -> MUST refuse!
        let patched =
            fold_inner_arm1_into_default_and_drop_outer_restart(&base_class, method, desc);
        let mut b = full_budget();
        let analysis = analyze_method(&patched, method, desc, &mut b);
        assert!(
            prove_record_pattern_switch_body(analysis.ir(), &recs, &[], &mut b)
                .unwrap()
                .is_none(),
            "{method} MUST be refused: {reason}"
        );
    }
}
