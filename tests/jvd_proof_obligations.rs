//! Acceptance tests for JV-D: read-only proof-obligation observations materialized through
//! `RecoveryEvidenceKind::ProofObligations` under the D3 evidence and budget contract.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};

use jarde::*;
use jarde_jvm::ir::Quality;
use jarde_reader::budget::{Budget, CancellationToken, Limits};
use jarde_reader::model::{ExecutionReport, TerminationReason};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("jarde-jvd-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn compile_java(dir: &Path, filename: &str, source: &str, release: Option<&str>) -> Vec<u8> {
    let src_path = dir.join(filename);
    if let Some(parent) = src_path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(&src_path, source).expect("write java source");
    let mut cmd = Command::new("javac");
    if let Some(rel) = release {
        cmd.arg("--release").arg(rel);
    }
    let output = cmd
        .arg("-cp")
        .arg(dir)
        .arg("-d")
        .arg(dir)
        .arg(&src_path)
        .output()
        .expect("invoke javac");
    assert!(
        output.status.success(),
        "javac failed for {filename}:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    fs::read(src_path.with_extension("class")).expect("read compiled class")
}

fn sample_class_bytes() -> Vec<u8> {
    let dir = TempDir::new("sample");
    let src = r#"package demo;

import java.util.function.Function;

public class ObsSample {
    public int value;
    public String tag;

    public static void nop() {
    }

    public int readA() {
        return this.value;
    }

    public int readB() {
        return this.value;
    }

    public String overload(int x) {
        return this.tag + ":" + x;
    }

    public String overload(String s) {
        return this.tag + ":" + s;
    }

    public String rich(String a, String b) {
        this.tag = a + "/" + b;
        Function<String, String> f = x -> x.trim();
        return f.apply(this.tag);
    }

    public static String refusedIndy(String a) {
        return a + "\u0001" + "\u0002";
    }
}
"#;
    compile_java(dir.path(), "demo/ObsSample.java", src, None)
}

fn open_single_class(bytes: &[u8]) -> (Engine, ArtifactSnapshot, PhysicalDefinitionId) {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("open budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("open class");
    let listed = engine
        .list_class_declarations(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &mut task_budget(&[]).expect("list budget"),
        )
        .expect("list declarations");
    let definition = listed.items[0].definition.clone();
    (engine, snapshot, definition)
}

fn environment(snapshot: &ArtifactSnapshot) -> ResolutionEnvironment {
    let domain = LoadDomain {
        loader: LoaderId("app".to_owned()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    ResolutionEnvironment {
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
    }
}

fn method_request(
    snapshot: &ArtifactSnapshot,
    definition: &PhysicalDefinitionId,
    method_name: &str,
    descriptor: &str,
) -> MethodAnalysisRequest {
    MethodAnalysisRequest {
        environment: environment(snapshot),
        method: PhysicalMethodId {
            owner: definition.clone(),
            name: JvmBytes(method_name.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
        },
        stages: AnalysisStage::ALL.to_vec(),
    }
}

fn recover_method(
    engine: &Engine,
    snapshot: &ArtifactSnapshot,
    definition: &PhysicalDefinitionId,
    name: &str,
    descriptor: &str,
    evidence: &RecoveryEvidenceRequest,
    budget: &mut Budget,
) -> RecoveredMethod {
    let req = method_request(snapshot, definition, name, descriptor);
    engine
        .recover_method_with_evidence(
            slice::from_ref(snapshot),
            SourceTarget::JAVA_8,
            &req,
            evidence,
            budget,
        )
        .expect("recover_method_with_evidence")
}

type CoreProjection<'a> = (
    &'a str,
    RecoveryOutcome,
    Quality,
    jarde::Representation,
    jarde::SyntaxStatus,
    RecoveryContent,
    &'a [&'static str],
    Vec<(&'a str, &'a str)>,
    Option<&'a ArtifactBinding>,
);

fn core_projection(report: &RecoveryReport) -> CoreProjection<'_> {
    (
        report.text.as_str(),
        report.outcome.clone(),
        report.quality,
        report.representation,
        report.syntax_status,
        report.content.clone(),
        report.fallbacks.as_slice(),
        report
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.message.as_str()))
            .collect(),
        report.artifact.binding(),
    )
}

#[test]
fn observation_toggle_preserves_text_outcome_core_diagnostics_and_existing_evidence() {
    let bytes = sample_class_bytes();
    let (engine, snapshot, definition) = open_single_class(&bytes);

    let methods = [
        ("nop", "()V"),
        ("readA", "()I"),
        (
            "rich",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        ),
        ("refusedIndy", "(Ljava/lang/String;)Ljava/lang/String;"),
    ];

    for (name, desc) in methods {
        let mut b_ess = task_budget(&[]).unwrap();
        let ess = recover_method(
            &engine,
            &snapshot,
            &definition,
            name,
            desc,
            &RecoveryEvidenceRequest::essential(),
            &mut b_ess,
        );
        let mut b_obs = task_budget(&[]).unwrap();
        let obs_only = recover_method(
            &engine,
            &snapshot,
            &definition,
            name,
            desc,
            &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::ProofObligations),
            &mut b_obs,
        );
        let mut b_rules = task_budget(&[]).unwrap();
        let rules_only = recover_method(
            &engine,
            &snapshot,
            &definition,
            name,
            desc,
            &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::RuleDetails),
            &mut b_rules,
        );
        let mut b_both = task_budget(&[]).unwrap();
        let rules_and_obs = recover_method(
            &engine,
            &snapshot,
            &definition,
            name,
            desc,
            &RecoveryEvidenceRequest::essential()
                .with_kind(RecoveryEvidenceKind::RuleDetails)
                .with_kind(RecoveryEvidenceKind::ProofObligations),
            &mut b_both,
        );
        let mut b_all = task_budget(&[]).unwrap();
        let all = recover_method(
            &engine,
            &snapshot,
            &definition,
            name,
            desc,
            &RecoveryEvidenceRequest::all(),
            &mut b_all,
        );

        let r_ess = ess.recovery();
        let r_obs = obs_only.recovery();
        let r_rules = rules_only.recovery();
        let r_both = rules_and_obs.recovery();
        let r_all = all.recovery();

        assert_eq!(
            core_projection(r_ess),
            core_projection(r_obs),
            "{name}: ProofObligations must not alter text, outcome, core diagnostics, or binding"
        );
        assert_eq!(core_projection(r_ess), core_projection(r_rules));
        assert_eq!(core_projection(r_ess), core_projection(r_both));
        assert_eq!(core_projection(r_ess), core_projection(r_all));

        // Existing RuleDetails records are identical with or without ProofObligations.
        assert_eq!(r_rules.lambdas, r_both.lambdas);
        assert_eq!(r_rules.concats, r_both.concats);
        assert_eq!(r_rules.fields, r_both.fields);
        assert_eq!(r_rules.news, r_both.news);
        assert_eq!(r_rules.declaration, r_both.declaration);

        // Essential and RuleDetails-only do not materialize proof obligations.
        assert_eq!(
            r_ess.evidence.state(RecoveryEvidenceKind::ProofObligations),
            EvidenceState::NotRequested
        );
        assert!(r_ess.proof_obligations.is_empty());
        assert_eq!(
            r_rules
                .evidence
                .state(RecoveryEvidenceKind::ProofObligations),
            EvidenceState::NotRequested
        );
        assert!(r_rules.proof_obligations.is_empty());

        // Obs-only, rules+obs, and all produce identical complete proof-obligation records.
        assert_eq!(
            r_obs.evidence.state(RecoveryEvidenceKind::ProofObligations),
            EvidenceState::Complete
        );
        assert_eq!(r_obs.proof_obligations, r_both.proof_obligations);
        assert_eq!(r_obs.proof_obligations, r_all.proof_obligations);
    }
}

#[test]
fn distinguishes_unobserved_proved_unproved_range_and_distinct_methods_at_same_bci() {
    let bytes = sample_class_bytes();
    let (engine, snapshot, definition) = open_single_class(&bytes);
    let obs_req =
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::ProofObligations);

    // 1. Unobserved rules on `nop()`: no fabricated lambda/concat/field/new proof records.
    let mut b = task_budget(&[]).unwrap();
    let nop = recover_method(
        &engine,
        &snapshot,
        &definition,
        "nop",
        "()V",
        &obs_req,
        &mut b,
    );
    let nop_r = nop.recovery();
    assert_eq!(
        nop_r.evidence.state(RecoveryEvidenceKind::ProofObligations),
        EvidenceState::Complete
    );
    for rule in ["lambda", "concat", "field", "new", "accessor", "enumswitch"] {
        assert!(
            !nop_r
                .proof_obligations
                .iter()
                .any(|o| o.rule.rule() == rule),
            "unobserved rule `{rule}` must not emit a fabricated record: {:?}",
            nop_r.proof_obligations
        );
    }

    // 2. Proved rules on `rich`: lambda, concat, field all observed as Proved with BCIs.
    let mut b = task_budget(&[]).unwrap();
    let rich = recover_method(
        &engine,
        &snapshot,
        &definition,
        "rich",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        &obs_req,
        &mut b,
    );
    let rich_r = rich.recovery();
    let proved_rules: BTreeSet<&str> = rich_r
        .proof_obligations
        .iter()
        .filter(|o| o.outcome == ProofObligationOutcome::Proved)
        .map(|o| o.rule.rule())
        .collect();
    assert!(
        proved_rules.contains("concat")
            && proved_rules.contains("field")
            && proved_rules.contains("lambda"),
        "expected proved concat/field/lambda observations, got {:?}",
        rich_r.proof_obligations
    );
    assert!(
        rich_r
            .proof_obligations
            .iter()
            .filter(|o| o.outcome == ProofObligationOutcome::Proved)
            .all(|o| o.code.is_none()),
        "Proved observations carry no refusal code"
    );

    // 3. Unproved refusal on `refusedIndy`: U+0002 StringConcatFactory records Unproved with A04 code.
    let mut b = task_budget(&[]).unwrap();
    let refused = recover_method(
        &engine,
        &snapshot,
        &definition,
        "refusedIndy",
        "(Ljava/lang/String;)Ljava/lang/String;",
        &obs_req,
        &mut b,
    );
    let refused_r = refused.recovery();
    let unproved: Vec<&ProofObligationRecord> = refused_r
        .proof_obligations
        .iter()
        .filter(|o| o.outcome == ProofObligationOutcome::Unproved)
        .collect();
    assert!(
        unproved.iter().any(|o| {
            o.rule.rule() == "lambda"
                && o.code.as_deref() == Some("jre_lambda_bootstrap")
                && o.bci.is_some()
        }),
        "expected Unproved jre_lambda_bootstrap observation, got {:?}",
        refused_r.proof_obligations
    );

    // 4. Same BCI across distinct methods (and overloads) keeps distinct PhysicalMethodId!
    let mut b1 = task_budget(&[]).unwrap();
    let read_a = recover_method(
        &engine,
        &snapshot,
        &definition,
        "readA",
        "()I",
        &obs_req,
        &mut b1,
    );
    let mut b2 = task_budget(&[]).unwrap();
    let read_b = recover_method(
        &engine,
        &snapshot,
        &definition,
        "readB",
        "()I",
        &obs_req,
        &mut b2,
    );
    let field_a = read_a
        .recovery()
        .proof_obligations
        .iter()
        .find(|o| o.rule.rule() == "field")
        .expect("field observation in readA");
    let field_b = read_b
        .recovery()
        .proof_obligations
        .iter()
        .find(|o| o.rule.rule() == "field")
        .expect("field observation in readB");
    assert_eq!(
        field_a.bci, field_b.bci,
        "both methods read `this.value` at same BCI"
    );
    assert!(field_a.method.is_some() && field_b.method.is_some());
    assert_ne!(
        field_a.method, field_b.method,
        "identical BCIs across distinct methods must carry distinct physical identities"
    );

    // Same check on overloaded methods `overload(I)` vs `overload(String)`.
    let mut b3 = task_budget(&[]).unwrap();
    let ov_i = recover_method(
        &engine,
        &snapshot,
        &definition,
        "overload",
        "(I)Ljava/lang/String;",
        &obs_req,
        &mut b3,
    );
    let mut b4 = task_budget(&[]).unwrap();
    let ov_s = recover_method(
        &engine,
        &snapshot,
        &definition,
        "overload",
        "(Ljava/lang/String;)Ljava/lang/String;",
        &obs_req,
        &mut b4,
    );
    let c_i = ov_i
        .recovery()
        .proof_obligations
        .iter()
        .find(|o| o.rule.rule() == "concat")
        .expect("concat observation in overload(I)");
    let c_s = ov_s
        .recovery()
        .proof_obligations
        .iter()
        .find(|o| o.rule.rule() == "concat")
        .expect("concat observation in overload(String)");
    assert_eq!(
        c_i.bci, c_s.bci,
        "both overloads have concat at identical BCI"
    );
    assert_ne!(
        c_i.method, c_s.method,
        "overloaded methods with same name and same BCI must carry distinct physical method IDs"
    );

    // 5. Driver BCI range excludes positioned observations outside the range.
    let mut b5 = task_budget(&[]).unwrap();
    let ranged = recover_method(
        &engine,
        &snapshot,
        &definition,
        "readA",
        "()I",
        &RecoveryEvidenceRequest::essential()
            .with_kind(RecoveryEvidenceKind::ProofObligations)
            .with_driver_bci_range(BytecodeRange::new(0, 1)),
        &mut b5,
    );
    let ranged_r = ranged.recovery();
    assert_eq!(
        ranged_r
            .evidence
            .state(RecoveryEvidenceKind::ProofObligations),
        EvidenceState::Complete
    );
    assert!(
        !ranged_r
            .proof_obligations
            .iter()
            .any(|o| o.rule.rule() == "field"),
        "field read at BCI 1 must be excluded by driver range [0, 1): {:?}",
        ranged_r.proof_obligations
    );
}

#[test]
fn observations_preserve_source_map_at_its_exact_ir_items_limit() {
    let (engine, snapshot, definition) = open_single_class(&sample_class_bytes());
    let map = RecoveryEvidenceKind::SourceMap;
    let observations = RecoveryEvidenceKind::ProofObligations;
    let map_only = RecoveryEvidenceRequest::essential().with_kind(map);
    let recover = |request: &RecoveryEvidenceRequest, budget: &mut Budget| {
        recover_method(
            &engine,
            &snapshot,
            &definition,
            "rich",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            request,
            budget,
        )
    };
    let mut ample = task_budget(&[]).unwrap();
    let anchor = recover(&map_only, &mut ample);
    let anchor = anchor.recovery();
    assert_eq!(anchor.evidence.state(map), EvidenceState::Complete);
    assert!(!anchor.source_map.is_empty());
    let mut limits = ample.limits().clone();
    limits.ir_items = match &anchor.execution {
        ExecutionReport::Complete { usage } => usage.ir_items,
        other => panic!("expected complete SourceMap anchor, got {other:?}"),
    };
    let baseline = recover(&map_only, &mut Budget::new(limits.clone()));
    let baseline = baseline.recovery();
    assert_eq!(baseline.evidence.state(map), EvidenceState::Complete);
    assert_eq!(baseline.source_map, anchor.source_map);
    assert!(matches!(
        baseline.execution,
        ExecutionReport::Complete { .. }
    ));

    let combined = recover(&map_only.with_kind(observations), &mut Budget::new(limits));
    let combined = combined.recovery();
    assert_eq!(combined.evidence.state(map), EvidenceState::Complete);
    assert_eq!(combined.source_map, baseline.source_map);
    let mut core = core_projection(combined);
    core.7.retain(|(code, _)| *code != "jre_output_budget");
    assert_eq!(core, core_projection(baseline));
    assert_eq!(
        combined.evidence.state(observations),
        EvidenceState::NotPerformed
    );
    assert!(combined.proof_obligations.is_empty());
    assert!(matches!(
        combined.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::IrItems
            },
            ..
        }
    ));
}

#[test]
fn tight_budget_truncates_observations_preserving_committed_text_and_expected_artifact_attaches() {
    let bytes = sample_class_bytes();
    let (engine, snapshot, definition) = open_single_class(&bytes);

    // Baseline essential run to obtain committed text, ArtifactBinding, and exact core IrItems usage.
    let mut base_budget = task_budget(&[]).unwrap();
    let essential = recover_method(
        &engine,
        &snapshot,
        &definition,
        "rich",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        &RecoveryEvidenceRequest::essential(),
        &mut base_budget,
    );
    let ess_r = essential.recovery();
    let binding = ess_r.artifact.binding().expect("committed binding").clone();
    let base_ir_items = match &ess_r.execution {
        ExecutionReport::Complete { usage } => usage.ir_items,
        other => panic!("expected Complete baseline, got {other:?}"),
    };

    // Ample post-hoc explanation with expected_artifact attaches ProofObligations cleanly.
    let mut explain_budget = task_budget(&[]).unwrap();
    let explained = recover_method(
        &engine,
        &snapshot,
        &definition,
        "rich",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        &RecoveryEvidenceRequest::essential()
            .with_kind(RecoveryEvidenceKind::ProofObligations)
            .with_expected_artifact(binding.clone()),
        &mut explain_budget,
    );
    let explained_r = explained.recovery();
    assert_eq!(explained_r.artifact.agreement(), &ArtifactAgreement::Agreed);
    assert!(
        explained_r.proof_obligations.len() >= 3,
        "rich method should have multiple proof obligations: {:?}",
        explained_r.proof_obligations
    );

    // Tight IrItems budget: allow exactly 1 observation record after core analysis commits text!
    let mut tight_limits = task_budget(&[]).unwrap().limits().clone();
    tight_limits.ir_items = base_ir_items + 1;
    let mut tight_budget = Budget::new(tight_limits);
    let truncated = recover_method(
        &engine,
        &snapshot,
        &definition,
        "rich",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        &RecoveryEvidenceRequest::essential()
            .with_kind(RecoveryEvidenceKind::ProofObligations)
            .with_expected_artifact(binding),
        &mut tight_budget,
    );
    let trunc_r = truncated.recovery();
    assert_eq!(
        trunc_r.text, ess_r.text,
        "tight evidence budget must never alter or drop the committed text"
    );
    assert_eq!(
        trunc_r
            .evidence
            .state(RecoveryEvidenceKind::ProofObligations),
        EvidenceState::Partial { delivered: 1 },
        "must report Partial {{ delivered: 1 }} when stopped after 1 record"
    );
    assert_eq!(trunc_r.proof_obligations.len(), 1);
    assert!(
        matches!(
            trunc_r.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded { .. },
                ..
            }
        ),
        "execution must honestly report BudgetExceeded stop, got {:?}",
        trunc_r.execution
    );
    assert!(
        trunc_r
            .diagnostics
            .iter()
            .any(|d| d.code == "jre_output_budget"),
        "stop diagnostic must be present: {:?}",
        trunc_r.diagnostics
    );

    // Pre-cancelled budget stops cleanly without claiming completion or emitting observations.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut cancel_budget = Budget::with_cancellation_token(Limits::default(), cancel);
    let req = method_request(
        &snapshot,
        &definition,
        "rich",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    );
    let cancelled = engine.recover_method_with_evidence(
        slice::from_ref(&snapshot),
        SourceTarget::JAVA_8,
        &req,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::ProofObligations),
        &mut cancel_budget,
    );
    assert!(
        matches!(cancelled, Err(jarde_reader::error::Error::Cancelled { .. }))
            || matches!(
                cancelled,
                Ok(ref m) if matches!(m.recovery().execution, ExecutionReport::Cancelled { .. })
            ),
        "expected Cancelled stop, got {cancelled:?}"
    );
}

const IRREDUCIBLE: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/changes/recover-proved-compound-statement-conditions/results/cycle-negative-validation-root-v1/fixtures/CompoundStatementConditionsIrreducible.class"
);

fn regions_and_obligations() -> RecoveryEvidenceRequest {
    RecoveryEvidenceRequest::essential()
        .with_kind(RecoveryEvidenceKind::RegionDetails)
        .with_kind(RecoveryEvidenceKind::ProofObligations)
}

/// A walk fallback with no registered rule stays in the body, RegionDetails, and diagnostics,
/// and does not become a `straight@1` proof obligation.
#[test]
fn irreducible_walk_fallback_keeps_region_details_without_an_obligation() {
    let (engine, snapshot, definition) = open_single_class(IRREDUCIBLE);
    let mut plain_budget = task_budget(&[]).unwrap();
    let plain = recover_method(
        &engine,
        &snapshot,
        &definition,
        "test",
        "(ZZZZLjava/lang/StringBuilder;)Ljava/lang/String;",
        &RecoveryEvidenceRequest::essential(),
        &mut plain_budget,
    );
    let mut budget = task_budget(&[]).unwrap();
    let observed = recover_method(
        &engine,
        &snapshot,
        &definition,
        "test",
        "(ZZZZLjava/lang/StringBuilder;)Ljava/lang/String;",
        &regions_and_obligations(),
        &mut budget,
    );
    let plain = plain.recovery();
    let report = observed.recovery();
    assert_eq!(report.text, plain.text);
    assert_eq!(report.fallbacks, plain.fallbacks);
    assert!(report.fallbacks.contains(&"jre_region_irreducible"));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "jre_region_irreducible")
    );
    let region = report
        .regions
        .iter()
        .find(|region| region.code == Some("jre_region_irreducible"))
        .expect("RegionDetails keeps the irreducible refusal");
    assert!(
        region.rule.is_none(),
        "no registered rule owns this walk fallback: {region:?}"
    );
    assert!(
        report.proof_obligations.iter().all(|obligation| {
            obligation.rule.rule() != "straight"
                && obligation.code.as_deref() != Some("jre_region_irreducible")
        }),
        "an ownerless irreducible region must not be recorded as straight@1: {:?}",
        report.proof_obligations
    );
}

/// `javac --release 8` nests a loop-test store inside `if`. The parent region is `if@1`
/// over blocks `[0, 9, 36]`; the registered refusal is `loop@1` at the latch `iinc` (BCI 21).
#[test]
fn nested_loop_refusal_uses_its_own_rule_and_not_the_parent_if_range() {
    let source = r#"public class NestedProof {
    static int conditional(char[] letters, char last, boolean on) {
        int count = 0;
        int index = 0;
        if (on) {
            do {
                if (letters[index] == 'x') count++;
                index++;
            } while ((last = letters[index]) != 0);
        } else { count = 17; }
        return count;
    }
}
"#;
    let bytes = compile_java(
        TempDir::new("nested").path(),
        "NestedProof.java",
        source,
        Some("8"),
    );
    let (engine, snapshot, definition) = open_single_class(&bytes);
    let recover = |request: &RecoveryEvidenceRequest| {
        let mut budget = task_budget(&[]).unwrap();
        recover_method(
            &engine,
            &snapshot,
            &definition,
            "conditional",
            "([CCZ)I",
            request,
            &mut budget,
        )
    };
    let observed = recover(&regions_and_obligations());
    let report = observed.recovery();
    let parent = report
        .regions
        .iter()
        .find(|region| {
            region
                .rule
                .as_ref()
                .is_some_and(|rule| rule.rule() == "if" && rule.version() == "1")
        })
        .expect("the enclosing if is a RegionDetails record");
    assert_eq!(parent.bci, 0);
    assert_eq!(parent.blocks, vec![0, 9, 36]);
    assert!(!parent.structured);
    assert_eq!(parent.code, Some("jre_region_unmet_precondition"));
    let message = parent
        .message
        .as_deref()
        .expect("the nested refusal is stated");
    assert!(message.contains("loop@1"), "{message}");
    assert!(message.contains("block at BCI 21"), "{message}");
    assert!(message.contains("instruction at BCI 21"), "{message}");
    assert!(report.diagnostics.iter().any(|diagnostic| diagnostic.code
        == "jre_region_unmet_precondition"
        && diagnostic.message.contains("BCI 21")));
    assert!(report.fallbacks.contains(&"jre_region_unmet_precondition"));

    let owned: Vec<_> = report
        .proof_obligations
        .iter()
        .filter(|obligation| obligation.code.as_deref() == Some("jre_region_unmet_precondition"))
        .collect();
    assert_eq!(owned.len(), 1, "{:?}", report.proof_obligations);
    let obligation = owned[0];
    assert_eq!(obligation.rule.rule(), "loop");
    assert_eq!(obligation.rule.version(), "1");
    assert_eq!(obligation.outcome, ProofObligationOutcome::Unproved);
    assert_eq!(obligation.bci, Some(21));
    assert_eq!(obligation.positions, vec![21]);
    assert_eq!(obligation.reason, message);
    assert!(
        report
            .proof_obligations
            .iter()
            .all(|obligation| obligation.rule.rule() != "if"
                && obligation.rule.rule() != "straight"
                && obligation.code.as_deref() != Some("jre_region_uncovered_blocks")),
        "parent rule, straight default, and ownerless uncovered blocks are not obligations: {:?}",
        report.proof_obligations
    );

    let at_range =
        recover(&regions_and_obligations().with_driver_bci_range(BytecodeRange::new(21, 24)));
    let at_report = at_range.recovery();
    assert!(
        at_report.proof_obligations.iter().any(|obligation| {
            obligation.rule.rule() == "loop"
                && obligation.rule.version() == "1"
                && obligation.code.as_deref() == Some("jre_region_unmet_precondition")
                && obligation.bci == Some(21)
                && obligation.positions == vec![21]
        }),
        "[21, 24) selects the refusal instruction: {:?}",
        at_report.proof_obligations
    );

    let parent_range =
        recover(&regions_and_obligations().with_driver_bci_range(BytecodeRange::new(0, 1)));
    let parent_report = parent_range.recovery();
    assert!(
        parent_report.regions.iter().any(|region| {
            region.bci == 0
                && region.blocks == vec![0, 9, 36]
                && region.code == Some("jre_region_unmet_precondition")
        }),
        "RegionDetails still selects the parent region by its own blocks: {:?}",
        parent_report.regions
    );
    assert!(
        parent_report
            .proof_obligations
            .iter()
            .all(|obligation| obligation.code.as_deref() != Some("jre_region_unmet_precondition")),
        "[0, 1) is the parent anchor, not the refusal: {:?}",
        parent_report.proof_obligations
    );
}
