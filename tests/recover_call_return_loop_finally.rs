//! The call-return loop keeps an explanation-only fallback anchored to its original blocks.
use jarde::*;
use std::collections::BTreeSet;
use std::slice;

const LEGS: &[(&str, &[u8])] = &[
    (
        "javac23 --release8",
        include_bytes!("fixtures/recover-call-return-loop-finally/v8/CallReturnFinally.class"),
    ),
    (
        "javac8",
        include_bytes!(
            "fixtures/recover-call-return-loop-finally/v8-javac8/CallReturnFinally.class"
        ),
    ),
];

fn assert_fallback(leg: &str, bytes: &[u8]) {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("CallReturnFinally"),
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
    let OperationOutcome::Performed(class) = engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    else {
        panic!("{leg}: expected a class report");
    };
    assert_eq!(class.methods.len(), 3, "all physical methods remain");
    let method = class
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"finReturn")
        .unwrap();
    assert_eq!(method.item.descriptor.raw().0, b"([I)I");
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("{leg}: expected a method report: {:?}", method.outcome);
    };
    assert_eq!(report.representation, Representation::Mixed, "{leg}");
    assert_eq!(report.quality, Quality::Fallback, "{leg}: {}", report.text);
    assert!(
        report.fallbacks.contains(&"jre_region_uncovered_blocks"),
        "{leg}: {:?}",
        report.fallbacks
    );
    assert!(
        report.rules.iter().all(|rule| rule.rule() != "finally"),
        "{leg}: {:?}",
        report.rules
    );
    assert_eq!(report.content, RecoveryContent::ExplanationOnly, "{leg}");
    assert!(!report.text.contains("finally {"), "{leg}: {}", report.text);

    let content = slice::from_ref(&snapshot);
    let analysis = jarde_jvm::analyze_method_ir(
        content,
        &MethodAnalysisRequest {
            environment: request.environment.build(content).unwrap(),
            method: method.item.identity.clone(),
            stages: vec![AnalysisStage::CanonicalCfg],
        },
        &mut budget,
    )
    .unwrap();
    let graph = analysis.ir().canonical().unwrap();
    assert!(graph.completeness().is_complete());
    // The whole-method local-scope quote names each original block start, including the
    // separate blocks for both normal completions and for the exceptional cleanup.
    let block_starts: BTreeSet<_> = graph
        .blocks()
        .iter()
        .flat_map(|block| block.blocks().iter().copied())
        .collect();
    assert_eq!(
        quoted_bcis(&report.text),
        block_starts,
        "{leg}: {}",
        report.text
    );
    let mut mapped = BTreeSet::new();
    for segment in report.source_map.segments() {
        let origins = segment.origin();
        for anchor in std::iter::once(origins.primary()).chain(origins.derived()) {
            assert_eq!(anchor.method(), Some(&method.item.identity), "{leg}");
        }
        let text = segment.text(&report.text);
        assert_eq!(origins.bcis(), quoted_bcis(text), "{leg}: {text}");
        mapped.extend(origins.bcis());
    }
    assert_eq!(mapped, block_starts, "{leg}: {}", report.text);
}

fn quoted_bcis(text: &str) -> BTreeSet<u32> {
    text.lines()
        .filter_map(|line| line.trim_start().strip_prefix("// @bytecode "))
        .flat_map(str::split_whitespace)
        .map(|bci| bci.parse().unwrap())
        .collect()
}

fn code(bytes: &[u8]) -> BytecodeInspection {
    let inspected = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes::from_unicode("finReturn"),
            descriptor: JvmBytes::from_unicode("([I)I"),
        },
        &mut task_budget(&[]).unwrap(),
    )
    .unwrap();
    assert!(inspected.stopped_at.is_none());
    inspected
}

#[test]
fn call_return_loop_finally_preserves_mapped_fallback() {
    for (leg, bytes) in LEGS {
        assert_fallback(leg, bytes);
    }
}

#[test]
fn call_return_loop_finally_refuses_a_cleanup_reading_the_loop_index() {
    let (_, original) = LEGS[0];
    let original_code = code(original);
    let return_cleanup = original_code.exception_handlers[0].end_bci;
    let element_load = original_code
        .instructions
        .iter()
        .find(|step| step.bci >= return_cleanup && step.opcode == 0x15)
        .unwrap();
    let index_increment = original_code
        .instructions
        .iter()
        .find(|step| step.opcode == 0x84)
        .unwrap();
    let mut changed = original.to_vec();
    let load_slot = element_load.operands_span.start as usize;
    let index_slot = changed[index_increment.operands_span.start as usize];
    assert_ne!(changed[load_slot], index_slot);
    // Change only the return copy's append(int) input from the element to the index.
    changed[load_slot] = index_slot;
    let changed_code = code(&changed);
    assert_eq!(changed_code.instructions, original_code.instructions);
    assert_eq!(
        changed_code.exception_handlers,
        original_code.exception_handlers
    );
    assert_fallback("changed cleanup argument", &changed);
}
