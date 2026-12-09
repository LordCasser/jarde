//! Fresh Java 8 recovery of the transfer gateway's instruction origins.

use jarde::*;
use std::slice;

const CLASS: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/short-circuit-chain-extra-entry/ChainExtraBoundary.class"
);

fn opened() -> (ArtifactSnapshot, ClassSourceRequest) {
    let mut budget = task_budget(&[]).expect("bounded default budget");
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(CLASS.to_vec()), &mut budget)
        .expect("frozen Java 8 class opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("ChainExtraBoundary"),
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
    (snapshot, request)
}

fn source(evidence: &RecoveryEvidenceRequest) -> ClassSourceReport {
    let (snapshot, request) = opened();
    let mut budget = task_budget(&[]).expect("bounded default budget");
    let OperationOutcome::Performed(report) = Engine::new()
        .class_source_with_evidence(slice::from_ref(&snapshot), &request, evidence, &mut budget)
        .expect("class source request succeeds")
    else {
        panic!("one standalone class must bind uniquely");
    };
    report
}

fn assign(evidence: &RecoveryEvidenceRequest) -> ClassSourceMethod {
    let report = source(evidence);
    report
        .methods
        .into_iter()
        .find(|method| method.item.name.raw().0 == b"assign")
        .expect("assign method exists")
}

#[test]
fn transfer_gateway_keeps_its_second_instruction_in_both_evidence_modes() {
    let essential = assign(&RecoveryEvidenceRequest::essential());
    let full = assign(&RecoveryEvidenceRequest::all());
    assert_eq!(
        essential.text, full.text,
        "evidence selection changed the body"
    );
    let ClassSourceOutcome::Recovered { report, .. } = &full.outcome else {
        panic!(
            "assign did not produce a recovery report: {:?}",
            full.outcome
        );
    };
    // BCI 25 contains the BCI 26 goto; both remain mapped after structured recovery.
    assert!(
        !report.source_map.of_bci(26).is_empty(),
        "the structured region lost its decoded goto at BCI 26"
    );
    assert!(!report.source_map.of_bci(8).is_empty());
    assert!(!report.text.contains("@bytecode"));
}

#[test]
fn dead_instruction_outside_the_canonical_graph_has_its_own_region_quote() {
    let bytes = include_bytes!("fixtures/p3-shared-tail/Cf03Ambiguous.class");
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .unwrap();
    let content = slice::from_ref(&snapshot);
    let bytecode = engine
        .inspect_method_bytecode(
            &snapshot,
            ClassTarget::Root,
            MethodSelector {
                name: JvmBytes(b"f".to_vec()),
                descriptor: JvmBytes(b"(ZII)I".to_vec()),
            },
            &mut budget,
        )
        .unwrap();
    let body = bytecode.inspection;
    assert!(body.stopped_at.is_none());
    let request = MethodAnalysisRequest {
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
        }
        .build(content)
        .unwrap(),
        method: PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: bytecode.source.location,
                class_bytes: bytecode.source.class_bytes,
                variant: PhysicalVariant::Base,
            },
            name: body.selector.name,
            descriptor: body.selector.descriptor,
        },
        stages: AnalysisStage::ALL.to_vec(),
    };
    let recover = |evidence| {
        engine
            .recover_method_with_evidence(
                content,
                jarde::SourceTarget::JAVA_8,
                &request,
                &evidence,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
    };
    let default = recover(RecoveryEvidenceRequest::default());
    let all = recover(RecoveryEvidenceRequest::all());
    let full = all.recovery();
    assert_eq!(default.recovery().text, full.text);
    assert!(default.recovery().source_map.is_empty());

    // The goto at 15 skips the athrow at 18. No branch or handler enters it.
    let overlap = [
        0, 1, 4, 5, 8, 11, 12, 15, 19, 20, 23, 25, 26, 27, 30, 33, 34, 35,
    ];
    let segments = full.source_map.segments();
    assert_eq!(segments.len(), 2);
    assert_eq!(full.regions.len(), 2);
    let mut mapped = Vec::new();
    for (code, expected, has_blocks) in [
        ("jre_region_ownership_overlap", overlap.as_slice(), true),
        ("jre_region_unaccounted_instruction", &[18][..], false),
    ] {
        assert!(full.fallbacks.contains(&code));
        let region = full.regions.iter().find(|r| r.code == Some(code)).unwrap();
        assert!(!region.structured);
        assert_eq!(!region.blocks.is_empty(), has_blocks, "{code}");
        let message = region.message.as_deref().unwrap();
        let quote = segments
            .iter()
            .find(|s| {
                s.text(&full.text)
                    .lines()
                    .any(|line| line.trim().strip_prefix("// ") == Some(message))
            })
            .expect("the mapped quote states its Region refusal");
        let quoted_bcis: Vec<u32> = quote
            .text(&full.text)
            .lines()
            .find_map(|line| line.trim().strip_prefix("// @bytecode "))
            .unwrap()
            .split_whitespace()
            .map(|bci| bci.parse().unwrap())
            .collect();
        assert_eq!(quoted_bcis, expected, "{code}");
        let origins = quote.origin();
        let bcis: Vec<_> = std::iter::once(origins.primary())
            .chain(origins.derived())
            .map(|anchor| {
                assert_eq!(anchor.method(), Some(&request.method), "{code}");
                anchor.bci()
            })
            .collect();
        assert_eq!(bcis, expected, "{code}");
        mapped.extend(bcis);
    }
    mapped.sort_unstable();
    let decoded: Vec<_> = body.instructions.iter().map(|insn| insn.bci).collect();
    assert_eq!(mapped, decoded);
}

#[test]
fn exhausted_source_budget_cannot_publish_a_complete_recovery() {
    let complete = source(&RecoveryEvidenceRequest::essential());
    let (snapshot, request) = opened();
    let mut limits = complete.limits.clone();
    limits.analysis_steps = complete.usage.analysis_steps - 1;
    let mut budget = Budget::new(limits);
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        )
        .expect("bounded class-source request is answered");
    match outcome {
        OperationOutcome::Incomplete(candidates) => assert!(matches!(
            candidates.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::AnalysisSteps
                },
                ..
            }
        )),
        OperationOutcome::Performed(report) => assert!(matches!(
            report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::AnalysisSteps
                },
                ..
            }
        )),
        other => panic!("unexpected bounded result: {other:?}"),
    }
}
