use crate::{
    DeclaringClass, MethodFacts, RecoveryFacts, RecoveryOutcome, RecoveryRequest, StopReason,
    facts::{ACC_ANNOTATION, ACC_INTERFACE},
    report::ClassInitializerStep,
};
use jarde_jvm::engine::analyze_method_ir;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, Limits, UsageSnapshot};
use jarde_reader::model::{
    ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId,
    PhysicalVariant,
};
use jarde_reader::view::{
    DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode, MultiReleasePolicy,
    PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
};

const INTERFACE_INIT: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-interface-field-initializers/v8/InterfaceInitProbe.class"
);
const EXTRA_EFFECT: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-interface-field-initializers/v8/negative/extra-effect/BoundaryProbe.class"
);
const FORWARD_READ: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-interface-field-initializers/v8/negative/forward-read/ForwardProbe.class"
);
const CONSTANT_PHASE: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/interface-field-initializers/constant-phase-boundary/PhaseProbe.class"
);
const EXCEPTION_EDGE: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/interface-field-initializers/forward-binding-exception-edge/exception-handler/ExceptionProbe.class"
);
const ENUM_HELPER_NORMAL: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/original/EnumSwitchSubject$1.class"
);
const ENUM_HELPER_SWAPPED: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/patched-map/EnumSwitchSubject$1.class"
);
const ENUM_HELPER_MULTI_WRITE: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/negative/multi-write/classes/EnumSwitchSubject$1.class"
);
const ENUM_HELPER_DUPLICATE_KEY: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/negative/duplicate-key/classes/EnumSwitchSubject$1.class"
);
const ENUM_HUE_NORMAL: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/original/Hue.class"
);
const ENUM_HUE_ALIASED: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/negative/aliased-enum/classes/Hue.class"
);
const ENUM_HUE_FACTORY_NULL_ELEMENT: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/negative/enum-values-array/factory-null-element-Hue.class"
);
const ENUM_HUE_VALUES_RETURNS_NULL: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/enum-switch-labels/negative/enum-values-array/values-returns-null-Hue.class"
);

struct Fixture {
    analysis: jarde_jvm::method_ir::MethodIrAnalysis,
    method: PhysicalMethodId,
    facts: RecoveryFacts,
}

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
        nested_depth: 8,
        dependency_depth: 4,
        elapsed_millis: u64::MAX,
    }
}

fn fixture(class_bytes: &[u8], class_name: &str) -> Fixture {
    fixture_method(class_bytes, class_name, "<clinit>", "()V")
}

fn fixture_method(
    class_bytes: &[u8],
    class_name: &str,
    method_name: &str,
    descriptor: &str,
) -> Fixture {
    let mut budget = Budget::new(limits());
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class_bytes.to_vec()), &mut budget)
        .expect("the checked-in class opens");
    let method = PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class_bytes).to_hex().to_string()),
                length: u64::try_from(class_bytes.len()).expect("fixture length fits u64"),
            },
            variant: PhysicalVariant::Base,
        },
        name: JvmBytes(method_name.as_bytes().to_vec()),
        descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
    };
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
    let environment = ResolutionEnvironment {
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
    };
    let request = MethodAnalysisRequest {
        environment,
        method: method.clone(),
        stages: AnalysisStage::ALL.to_vec(),
    };
    let analysis = analyze_method_ir(&[snapshot], &request, &mut budget)
        .expect("the class initializer analysis runs");
    let facts = RecoveryFacts::new(
        MethodFacts::new(method_name, descriptor, 0)
            .with_access_flags(0x0008)
            .with_declaring_class(DeclaringClass::new(class_name, 0x0601)),
    );
    Fixture {
        analysis,
        method,
        facts,
    }
}

fn enum_map_result(class_bytes: &[u8]) -> Result<crate::enumswitch::EnumSwitchMapProof, String> {
    let fixture = fixture(class_bytes, "EnumSwitchSubject$1");
    let mut budget = Budget::new(limits());
    crate::enumswitch::prove_enum_switch_map_initializer(
        fixture.analysis.ir(),
        b"EnumSwitchSubject$1",
        b"$SwitchMap$Hue",
        &JvmBytes::from_unicode("Hue"),
        &[b"RED".to_vec(), b"BLUE".to_vec(), b"GREEN".to_vec()],
        &[1, 2],
        &mut budget,
    )
    .expect("the proof walk stays within the test budget")
}

fn enum_identity_result(class_bytes: &[u8]) -> Result<(), String> {
    let initializer = fixture_method(class_bytes, "Hue", "<clinit>", "()V");
    let constructor = fixture_method(class_bytes, "Hue", "<init>", "(Ljava/lang/String;I)V");
    let values_factory = fixture_method(class_bytes, "Hue", "$values", "()[LHue;");
    let values_method = fixture_method(class_bytes, "Hue", "values", "()[LHue;");
    let owner = JvmBytes::from_unicode("Hue");
    let mut budget = Budget::new(limits());
    crate::enumswitch::prove_enum_constant_ordinals(
        initializer.analysis.ir(),
        &[(&owner, constructor.analysis.ir())],
        (
            Some(values_factory.analysis.ir()),
            values_method.analysis.ir(),
        ),
        &owner,
        &[b"RED".to_vec(), b"BLUE".to_vec(), b"GREEN".to_vec()],
        &JvmBytes::from_unicode("$VALUES"),
        &mut budget,
    )
    .expect("enum identity proof remains within the test budget")
}

#[test]
fn enum_map_proof_follows_real_initializer_stores_instead_of_field_or_key_order() {
    let normal = enum_map_result(ENUM_HELPER_NORMAL).expect("normal map proof");
    assert_eq!(
        normal
            .entries
            .iter()
            .map(|entry| (entry.key, entry.constant.as_slice(), entry.store_bci))
            .collect::<Vec<_>>(),
        vec![(1, b"RED".as_slice(), 19), (2, b"BLUE".as_slice(), 34)]
    );
    assert_eq!(normal.allocation_bci, 4);
    assert_eq!(normal.table_write_bci, 6);
    assert_eq!(normal.entries[0].handler_bci, 23);
    assert_eq!(normal.entries[1].handler_bci, 38);

    let swapped = enum_map_result(ENUM_HELPER_SWAPPED).expect("swapped map proof");
    assert_eq!(
        swapped
            .entries
            .iter()
            .map(|entry| (entry.key, entry.constant.as_slice(), entry.store_bci))
            .collect::<Vec<_>>(),
        vec![(2, b"RED".as_slice(), 19), (1, b"BLUE".as_slice(), 34)]
    );
}

#[test]
fn enum_map_proof_refuses_multiple_writes_and_non_unique_keys() {
    let multiple =
        enum_map_result(ENUM_HELPER_MULTI_WRITE).expect_err("multiple RED stores refuse");
    assert!(
        !multiple.is_empty(),
        "multiple-write refusal names its boundary"
    );

    let duplicate = enum_map_result(ENUM_HELPER_DUPLICATE_KEY).expect_err("duplicate key refuses");
    assert!(duplicate.contains("repeats"), "{duplicate}");
}

#[test]
fn enum_identity_proof_accepts_distinct_ordinals_and_refuses_aliased_fields() {
    enum_identity_result(ENUM_HUE_NORMAL)
        .expect("ordinary javac enum constants have distinct objects");
    let aliased = enum_identity_result(ENUM_HUE_ALIASED)
        .expect_err("the verifier-valid alias must fail the constant identity proof");
    assert!(aliased.contains("enum <clinit>"), "{aliased}");
}

#[test]
fn enum_identity_proof_consumes_the_actual_factory_and_public_values_bodies() {
    let initializer = fixture_method(ENUM_HUE_NORMAL, "Hue", "<clinit>", "()V");
    let mut budget = Budget::new(limits());
    assert_eq!(
        crate::enumswitch::enum_values_factory_name(
            initializer.analysis.ir(),
            &JvmBytes::from_unicode("Hue"),
            &JvmBytes::from_unicode("$VALUES"),
            &mut budget,
        )
        .expect("factory target lookup remains within budget")
        .expect("the actual callref names the factory"),
        JvmBytes::from_unicode("$values")
    );
    let bad_factory = enum_identity_result(ENUM_HUE_FACTORY_NULL_ELEMENT)
        .expect_err("an altered factory element must refuse enum projection");
    assert!(bad_factory.contains("factory"), "{bad_factory}");
    let bad_values = enum_identity_result(ENUM_HUE_VALUES_RETURNS_NULL)
        .expect_err("a public values() returning null must refuse enum projection");
    assert!(bad_values.contains("public values()"), "{bad_values}");
}

fn ir_items(usage: &UsageSnapshot) -> u64 {
    usage.ir_items
}

fn report_usage(report: &crate::RecoveryReport) -> &UsageSnapshot {
    match &report.execution {
        jarde_reader::model::ExecutionReport::Complete { usage }
        | jarde_reader::model::ExecutionReport::Partial { usage, .. }
        | jarde_reader::model::ExecutionReport::Cancelled { usage }
        | jarde_reader::model::ExecutionReport::Failed { usage, .. } => usage,
    }
}

fn clear_sidecar_usage(report: &mut crate::RecoveryReport) {
    let usage = match &mut report.execution {
        jarde_reader::model::ExecutionReport::Complete { usage }
        | jarde_reader::model::ExecutionReport::Partial { usage, .. }
        | jarde_reader::model::ExecutionReport::Cancelled { usage }
        | jarde_reader::model::ExecutionReport::Failed { usage, .. } => usage,
    };
    usage.elapsed_millis = 0;
    usage.ir_items = 0;
}

#[test]
fn class_source_sidecar_keeps_field_identity_rhs_and_bytecode_order() {
    let fixture = fixture(INTERFACE_INIT, "InterfaceInitProbe");
    let request = RecoveryRequest::new(
        fixture.analysis.ir(),
        &fixture.facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    );
    let mut budget = Budget::new(limits());
    let recovered = crate::report::recover_for_class_source(
        &request,
        &mut budget,
        crate::report::ClassSourceOptions::default(),
        None,
    );
    assert!(
        recovered.report.produced(),
        "{:?}",
        recovered.report.outcome
    );
    let candidates = recovered
        .candidates
        .initializer
        .expect("`<clinit>` gets its sidecar");
    assert_eq!(candidates.member.as_ref(), Some(&fixture.method));

    let writes: Vec<_> = candidates
        .steps
        .iter()
        .filter_map(|step| match step {
            ClassInitializerStep::FieldWrite(write) => Some(write),
            ClassInitializerStep::Other { .. } => None,
        })
        .collect();
    assert_eq!(writes.len(), 3, "{:?}", candidates.steps);
    assert_eq!(
        writes
            .iter()
            .map(|write| (
                write.order,
                write.bci,
                write.name.clone(),
                write.descriptor.clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (0, 5, "FIRST", "Ljava/lang/String;"),
            (1, 13, "SECOND", "Ljava/lang/String;"),
            (2, 25, "TOTAL", "I"),
        ]
        .into_iter()
        .map(|(order, bci, name, descriptor)| (
            order,
            bci,
            JvmBytes::from_unicode(name),
            JvmBytes::from_unicode(descriptor)
        ))
        .collect::<Vec<_>>()
    );
    assert_eq!(
        writes[2]
            .field_reads
            .as_ref()
            .expect("same-run field claims account for TOTAL's RHS reads")
            .iter()
            .map(|read| (
                read.bci,
                read.owner.clone(),
                read.name.clone(),
                read.descriptor.clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (16, "InterfaceInitProbe", "FIRST", "Ljava/lang/String;"),
            (19, "InterfaceInitProbe", "SECOND", "Ljava/lang/String;"),
        ]
        .into_iter()
        .map(|(bci, owner, name, descriptor)| (
            bci,
            JvmBytes::from_unicode(owner),
            JvmBytes::from_unicode(name),
            JvmBytes::from_unicode(descriptor)
        ))
        .collect::<Vec<_>>()
    );
    assert!(writes[0].field_reads.as_ref().unwrap().is_empty());
    assert!(writes[1].field_reads.as_ref().unwrap().is_empty());
    assert!(!candidates.has_exception_handlers);
    for write in &writes {
        assert_eq!(write.owner, JvmBytes::from_unicode("InterfaceInitProbe"));
        assert_eq!(JvmBytes::from_unicode(&write.spelled_name), write.name);
        assert!(write.is_static);
        assert_eq!(write.source.primary().bci(), write.bci);
        assert!(write.has_receiver);
    }
    assert!(matches!(
        &writes[0].value.kind,
        crate::ast::ExprKind::Call { .. }
    ));
    assert_eq!(writes[0].value.origin.primary().bci(), 2);
    assert!(candidates.steps.iter().all(|step| match step {
        ClassInitializerStep::FieldWrite(write) => write.order < candidates.steps.len(),
        ClassInitializerStep::Other { order, .. } => *order < candidates.steps.len(),
    }));
}

#[test]
fn sidecar_keeps_forward_and_constant_phase_reads_at_their_real_bcis() {
    for (class_bytes, class_name, expected_name, expected_descriptor, expected_bci) in [
        (FORWARD_READ, "ForwardProbe", "LATE", "I", 0),
        (CONSTANT_PHASE, "PhaseProbe", "LATE", "I", 0),
    ] {
        let fixture = fixture(class_bytes, class_name);
        let request = RecoveryRequest::new(
            fixture.analysis.ir(),
            &fixture.facts,
            crate::pass::JAVA_8,
            jarde_reader::view::RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: jarde_reader::view::LayoutMode::Generic,
            },
        );
        let mut budget = Budget::new(limits());
        let recovered = crate::report::recover_for_class_source(
            &request,
            &mut budget,
            crate::report::ClassSourceOptions::default(),
            None,
        );
        assert!(
            recovered.report.produced(),
            "{:?}",
            recovered.report.outcome
        );
        let candidates = recovered
            .candidates
            .initializer
            .expect("the interface clinit has a sidecar");
        assert!(!candidates.has_exception_handlers);
        let field_write = candidates
            .steps
            .iter()
            .find_map(|step| match step {
                ClassInitializerStep::FieldWrite(write) if write.name.0.as_slice() == b"EARLY" => {
                    Some(write)
                }
                ClassInitializerStep::FieldWrite(_) | ClassInitializerStep::Other { .. } => None,
            })
            .expect("EARLY has a recovered field write");
        let reads = field_write
            .field_reads
            .as_ref()
            .expect("the RHS field read has an exact field@1 claim");
        assert_eq!(reads.len(), 1);
        assert_eq!(reads[0].bci, expected_bci);
        assert_eq!(reads[0].owner, JvmBytes::from_unicode(class_name));
        assert_eq!(reads[0].name, JvmBytes::from_unicode(expected_name));
        assert_eq!(
            reads[0].descriptor,
            JvmBytes::from_unicode(expected_descriptor)
        );
        assert!(reads[0].is_static);
    }
}

#[test]
fn sidecar_marks_a_real_exception_handler_and_never_calls_it_a_linear_body() {
    let fixture = fixture(EXCEPTION_EDGE, "ExceptionProbe");
    let request = RecoveryRequest::new(
        fixture.analysis.ir(),
        &fixture.facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    );
    let mut budget = Budget::new(limits());
    let recovered = crate::report::recover_for_class_source(
        &request,
        &mut budget,
        crate::report::ClassSourceOptions::default(),
        None,
    );
    assert!(
        recovered.report.produced(),
        "{:?}",
        recovered.report.outcome
    );
    let candidates = recovered
        .candidates
        .initializer
        .expect("the interface clinit has a sidecar");
    assert!(candidates.has_exception_handlers);
}

#[test]
fn candidate_sequence_keeps_unclaimed_top_level_effects_visible() {
    let fixture = fixture(EXTRA_EFFECT, "BoundaryProbe");
    let request = RecoveryRequest::new(
        fixture.analysis.ir(),
        &fixture.facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    );
    let mut budget = Budget::new(limits());
    let recovered = crate::report::recover_for_class_source(
        &request,
        &mut budget,
        crate::report::ClassSourceOptions::default(),
        None,
    );
    assert!(
        recovered.report.produced(),
        "{:?}",
        recovered.report.outcome
    );
    let candidates = recovered
        .candidates
        .initializer
        .expect("`<clinit>` gets its sidecar");
    assert_eq!(candidates.member.as_ref(), Some(&fixture.method));
    assert_eq!(candidates.steps.len(), 4, "{:?}", candidates.steps);
    assert!(matches!(
        &candidates.steps[2],
        ClassInitializerStep::Other {
            order: 2,
            bci: 16,
            kind: crate::report::ClassInitializerStatementKind::Expression,
        }
    ));
    assert!(matches!(
        &candidates.steps[3],
        ClassInitializerStep::Other {
            order: 3,
            bci: 19,
            kind: crate::report::ClassInitializerStatementKind::Return,
        }
    ));
}

#[test]
fn candidate_collection_budget_refusal_is_a_real_stop_without_a_partial_sidecar() {
    let fixture = fixture(INTERFACE_INIT, "InterfaceInitProbe");
    let request = RecoveryRequest::new(
        fixture.analysis.ir(),
        &fixture.facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    );
    let mut complete_budget = Budget::new(limits());
    let complete = crate::report::recover_for_class_source(
        &request,
        &mut complete_budget,
        crate::report::ClassSourceOptions::default(),
        None,
    );
    assert!(complete.report.produced(), "{:?}", complete.report.outcome);
    let candidates = complete
        .candidates
        .initializer
        .expect("eligible interface initializer");
    let first_candidate_bci = match &candidates.steps[0] {
        ClassInitializerStep::FieldWrite(write) => write.bci,
        ClassInitializerStep::Other { bci, .. } => *bci,
    };

    let ineligible_facts = RecoveryFacts::new(
        MethodFacts::new("<clinit>", "()V", 0)
            .with_access_flags(0x0008)
            .with_declaring_class(DeclaringClass::new(
                "InterfaceInitProbe",
                ACC_INTERFACE | ACC_ANNOTATION,
            )),
    );
    let ineligible_request = RecoveryRequest::new(
        fixture.analysis.ir(),
        &ineligible_facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    );

    let complete_items = ir_items(report_usage(&complete.report));
    let mut found = None;
    for ir_items_limit in 0..=complete_items {
        let mut bounded = limits();
        bounded.ir_items = ir_items_limit;
        let mut budget = Budget::new(bounded);
        let stopped = crate::report::recover_for_class_source(
            &request,
            &mut budget,
            crate::report::ClassSourceOptions::default(),
            None,
        );
        if matches!(
            stopped.report.outcome,
            RecoveryOutcome::Stopped(StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                at: Some(at),
                ..
            }) if at == first_candidate_bci
        ) {
            let mut ineligible_bounded = limits();
            ineligible_bounded.ir_items = ir_items_limit;
            let mut ineligible_budget = Budget::new(ineligible_bounded);
            let ineligible = crate::report::recover_for_class_source(
                &ineligible_request,
                &mut ineligible_budget,
                crate::report::ClassSourceOptions::default(),
                None,
            );
            if ineligible.report.produced() {
                found = Some(stopped);
                break;
            }
        }
    }
    let stopped = found.expect("budget refusal occurs during eligible initializer candidates");
    assert!(stopped.candidates.initializer.is_none());
    assert!(stopped.report.text.is_empty());

    let mut output_bounded = limits();
    output_bounded.output_bytes = 0;
    let mut budget = Budget::new(output_bounded);
    let stopped = crate::report::recover_for_class_source(
        &request,
        &mut budget,
        crate::report::ClassSourceOptions::default(),
        None,
    );
    assert!(matches!(
        stopped.report.outcome,
        RecoveryOutcome::Stopped(_)
    ));
    assert!(stopped.candidates.initializer.is_none());
}

#[test]
fn initializer_sidecar_covers_ordinary_classes_and_interfaces_but_not_annotations() {
    let fixture = fixture(INTERFACE_INIT, "InterfaceInitProbe");
    for flags in [0x0001, ACC_INTERFACE, ACC_INTERFACE | ACC_ANNOTATION] {
        let facts = RecoveryFacts::new(
            MethodFacts::new("<clinit>", "()V", 0)
                .with_access_flags(0x0008)
                .with_declaring_class(DeclaringClass::new("InterfaceInitProbe", flags)),
        );
        let request = RecoveryRequest::new(
            fixture.analysis.ir(),
            &facts,
            crate::pass::JAVA_8,
            jarde_reader::view::RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: jarde_reader::view::LayoutMode::Generic,
            },
        );

        let mut ordinary_budget = Budget::new(limits());
        let mut expected = crate::recover(&request, &mut ordinary_budget);
        let mut adapter_budget = Budget::new(limits());
        let mut actual = crate::report::recover_for_class_source(
            &request,
            &mut adapter_budget,
            crate::report::ClassSourceOptions::default(),
            None,
        );

        assert_eq!(
            actual.candidates.initializer.is_some(),
            flags & ACC_ANNOTATION == 0,
            "class flags {flags:#06x}"
        );
        clear_sidecar_usage(&mut expected);
        clear_sidecar_usage(&mut actual.report);
        assert_eq!(actual.report, expected, "class flags {flags:#06x}");
    }
}

struct MiniCp {
    entries: Vec<Vec<u8>>,
}

impl MiniCp {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
    fn push_entry(&mut self, bytes: Vec<u8>) -> u16 {
        self.entries.push(bytes);
        u16::try_from(self.entries.len()).unwrap()
    }
    fn utf8(&mut self, s: &[u8]) -> u16 {
        let mut b = vec![1];
        b.extend_from_slice(&u16::try_from(s.len()).unwrap().to_be_bytes());
        b.extend_from_slice(s);
        self.push_entry(b)
    }
    fn string(&mut self, s: &[u8]) -> u16 {
        let idx = self.utf8(s);
        let mut b = vec![8];
        b.extend_from_slice(&idx.to_be_bytes());
        self.push_entry(b)
    }
    fn class(&mut self, name: &[u8]) -> u16 {
        let idx = self.utf8(name);
        let mut b = vec![7];
        b.extend_from_slice(&idx.to_be_bytes());
        self.push_entry(b)
    }
    fn nat(&mut self, name: &[u8], desc: &[u8]) -> u16 {
        let n = self.utf8(name);
        let d = self.utf8(desc);
        let mut b = vec![12];
        b.extend_from_slice(&n.to_be_bytes());
        b.extend_from_slice(&d.to_be_bytes());
        self.push_entry(b)
    }
    fn fieldref(&mut self, owner: u16, name: &[u8], desc: &[u8]) -> u16 {
        let nat = self.nat(name, desc);
        let mut b = vec![9];
        b.extend_from_slice(&owner.to_be_bytes());
        b.extend_from_slice(&nat.to_be_bytes());
        self.push_entry(b)
    }
    fn methodref(&mut self, owner: u16, name: &[u8], desc: &[u8]) -> u16 {
        let nat = self.nat(name, desc);
        let mut b = vec![10];
        b.extend_from_slice(&owner.to_be_bytes());
        b.extend_from_slice(&nat.to_be_bytes());
        self.push_entry(b)
    }
}

type MiniClassMethod = (u16, u16, u16, u16, u16, Vec<u8>, Vec<(u16, u16, u16, u16)>);

fn assemble_class(
    cp: MiniCp,
    access: u16,
    this_cls: u16,
    super_cls: u16,
    code_utf8: u16,
    fields: &[(u16, u16, u16)],
    methods: &[MiniClassMethod],
) -> Vec<u8> {
    fn u16_be(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0xcafebabe_u32.to_be_bytes());
    u16_be(&mut out, 0);
    u16_be(&mut out, 49); // Java 5 (no StackMapTable required)
    u16_be(&mut out, u16::try_from(cp.entries.len() + 1).unwrap());
    for e in &cp.entries {
        out.extend_from_slice(e);
    }
    u16_be(&mut out, access);
    u16_be(&mut out, this_cls);
    u16_be(&mut out, super_cls);
    u16_be(&mut out, 0); // interfaces
    u16_be(&mut out, u16::try_from(fields.len()).unwrap());
    for &(flags, name, desc) in fields {
        u16_be(&mut out, flags);
        u16_be(&mut out, name);
        u16_be(&mut out, desc);
        u16_be(&mut out, 0);
    }
    u16_be(&mut out, u16::try_from(methods.len()).unwrap());
    for (flags, name, desc, max_stack, max_locals, code, handlers) in methods {
        u16_be(&mut out, *flags);
        u16_be(&mut out, *name);
        u16_be(&mut out, *desc);
        u16_be(&mut out, 1); // Code attribute
        let mut attr = Vec::new();
        u16_be(&mut attr, *max_stack);
        u16_be(&mut attr, *max_locals);
        attr.extend_from_slice(&u32::try_from(code.len()).unwrap().to_be_bytes());
        attr.extend_from_slice(code);
        u16_be(&mut attr, u16::try_from(handlers.len()).unwrap());
        for &(s, e, h, t) in handlers {
            u16_be(&mut attr, s);
            u16_be(&mut attr, e);
            u16_be(&mut attr, h);
            u16_be(&mut attr, t);
        }
        u16_be(&mut attr, 0);
        u16_be(&mut out, code_utf8);
        out.extend_from_slice(&u32::try_from(attr.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&attr);
    }
    u16_be(&mut out, 0); // class attributes
    out
}

fn push_u16_op(code: &mut Vec<u8>, op: u8, cp: u16) {
    code.push(op);
    code.extend_from_slice(&cp.to_be_bytes());
}

fn push_ldc(code: &mut Vec<u8>, cp: u16) {
    if cp <= 255 {
        code.push(0x12);
        code.push(cp as u8);
    } else {
        push_u16_op(code, 0x13, cp);
    }
}

#[derive(Clone, Copy)]
enum Jdk8EnumMutation {
    None,
    SwapOrdinals,
    ModifyCtorSlot2,
    MutateValuesInClinit,
    UnclonedValues,
}

fn build_jdk8_simple_enum(mutation: Jdk8EnumMutation) -> Vec<u8> {
    let mut cp = MiniCp::new();
    let code_u = cp.utf8(b"Code");
    let this_c = cp.class(b"Color");
    let super_c = cp.class(b"java/lang/Enum");
    let arr_c = cp.class(b"[LColor;");
    let a_s = cp.string(b"A");
    let b_s = cp.string(b"B");
    let a_f = cp.fieldref(this_c, b"A", b"LColor;");
    let b_f = cp.fieldref(this_c, b"B", b"LColor;");
    let values_f = cp.fieldref(this_c, b"$VALUES", b"[LColor;");
    let enum_init = cp.methodref(super_c, b"<init>", b"(Ljava/lang/String;I)V");
    let self_init = cp.methodref(this_c, b"<init>", b"(Ljava/lang/String;I)V");
    let arr_clone = cp.methodref(arr_c, b"clone", b"()Ljava/lang/Object;");
    let name_a = cp.utf8(b"A");
    let name_b = cp.utf8(b"B");
    let desc_color = cp.utf8(b"LColor;");
    let name_values_f = cp.utf8(b"$VALUES");
    let desc_arr = cp.utf8(b"[LColor;");
    let m_clinit = cp.utf8(b"<clinit>");
    let d_void = cp.utf8(b"()V");
    let m_init = cp.utf8(b"<init>");
    let d_init = cp.utf8(b"(Ljava/lang/String;I)V");
    let m_values = cp.utf8(b"values");
    let d_values = cp.utf8(b"()[LColor;");

    // <init>(String, int)V
    let mut init_code = Vec::new();
    init_code.push(0x2a); // aload_0
    init_code.push(0x2b); // aload_1
    if matches!(mutation, Jdk8EnumMutation::ModifyCtorSlot2) {
        init_code.extend_from_slice(&[0x84, 2, 1]); // iinc 2, 1
    }
    init_code.push(0x1c); // iload_2
    push_u16_op(&mut init_code, 0xb7, enum_init); // invokespecial Enum.<init>
    init_code.push(0xb1); // return

    // values()[LColor;
    let mut values_code = Vec::new();
    push_u16_op(&mut values_code, 0xb2, values_f); // getstatic $VALUES
    if !matches!(mutation, Jdk8EnumMutation::UnclonedValues) {
        push_u16_op(&mut values_code, 0xb6, arr_clone); // invokevirtual clone
        push_u16_op(&mut values_code, 0xc0, arr_c); // checkcast [LColor;
    }
    values_code.push(0xb0); // areturn

    // <clinit>()V (native JDK 8 inline $VALUES!)
    let (ord_a, ord_b) = if matches!(mutation, Jdk8EnumMutation::SwapOrdinals) {
        (0x04, 0x03) // 1, 0 (swapped!)
    } else {
        (0x03, 0x04) // 0, 1
    };
    let mut clinit_code = Vec::new();
    push_u16_op(&mut clinit_code, 0xbb, this_c); // new Color
    clinit_code.push(0x59); // dup
    push_ldc(&mut clinit_code, a_s); // ldc "A"
    clinit_code.push(ord_a); // iconst_0
    push_u16_op(&mut clinit_code, 0xb7, self_init);
    push_u16_op(&mut clinit_code, 0xb3, a_f); // putstatic A
    push_u16_op(&mut clinit_code, 0xbb, this_c); // new Color
    clinit_code.push(0x59); // dup
    push_ldc(&mut clinit_code, b_s); // ldc "B"
    clinit_code.push(ord_b); // iconst_1
    push_u16_op(&mut clinit_code, 0xb7, self_init);
    push_u16_op(&mut clinit_code, 0xb3, b_f); // putstatic B
    clinit_code.push(0x05); // iconst_2
    push_u16_op(&mut clinit_code, 0xbd, this_c); // anewarray Color
    clinit_code.extend_from_slice(&[0x59, 0x03]); // dup; iconst_0
    push_u16_op(&mut clinit_code, 0xb2, a_f); // getstatic A
    clinit_code.push(0x53); // aastore
    clinit_code.extend_from_slice(&[0x59, 0x04]); // dup; iconst_1
    push_u16_op(&mut clinit_code, 0xb2, b_f); // getstatic B
    clinit_code.push(0x53); // aastore
    push_u16_op(&mut clinit_code, 0xb3, values_f); // putstatic $VALUES
    if matches!(mutation, Jdk8EnumMutation::MutateValuesInClinit) {
        push_u16_op(&mut clinit_code, 0xb2, values_f); // getstatic $VALUES
        clinit_code.push(0x03); // iconst_0
        push_u16_op(&mut clinit_code, 0xb2, b_f); // getstatic B
        clinit_code.push(0x53); // aastore (mutates $VALUES!)
    }
    clinit_code.push(0xb1); // return

    assemble_class(
        cp,
        0x4031,
        this_c,
        super_c,
        code_u,
        &[
            (0x4019, name_a, desc_color),
            (0x4019, name_b, desc_color),
            (0x101a, name_values_f, desc_arr),
        ],
        &[
            (0x0002, m_init, d_init, 4, 3, init_code, Vec::new()),
            (0x0009, m_values, d_values, 2, 0, values_code, Vec::new()),
            (0x0008, m_clinit, d_void, 5, 0, clinit_code, Vec::new()),
        ],
    )
}

#[test]
fn jdk8_inline_simple_enum_is_proved_and_ordinal_or_values_mutations_refuse() {
    let owner = JvmBytes::from_unicode("Color");
    let constants = vec![b"A".to_vec(), b"B".to_vec()];
    let values_field = JvmBytes::from_unicode("$VALUES");

    let run_check = |bytes: &[u8], constants: &[Vec<u8>]| {
        let clinit = fixture_method(bytes, "Color", "<clinit>", "()V");
        let ctor = fixture_method(bytes, "Color", "<init>", "(Ljava/lang/String;I)V");
        let values = fixture_method(bytes, "Color", "values", "()[LColor;");
        let mut budget = Budget::new(limits());
        crate::enumswitch::prove_enum_constant_ordinals(
            clinit.analysis.ir(),
            &[(&owner, ctor.analysis.ir())],
            (None, values.analysis.ir()),
            &owner,
            constants,
            &values_field,
            &mut budget,
        )
        .expect("stays within test budget")
    };

    let clean = build_jdk8_simple_enum(Jdk8EnumMutation::None);
    run_check(&clean, &constants).expect("native JDK 8 inline $VALUES simple enum must prove");

    // Duplicate enum constant list must refuse.
    let dup_err = run_check(&clean, &[b"A".to_vec(), b"A".to_vec()])
        .expect_err("duplicate enum constants must refuse");
    assert!(dup_err.contains("unique"), "{dup_err}");

    // Swapped ordinals must refuse.
    let swapped = build_jdk8_simple_enum(Jdk8EnumMutation::SwapOrdinals);
    let swap_err = run_check(&swapped, &constants).expect_err("swapped ordinals must refuse");
    assert!(swap_err.contains("ordinal"), "{swap_err}");

    // Constructor modifying slot 2 before Enum.<init> must refuse.
    let mod_ctor = build_jdk8_simple_enum(Jdk8EnumMutation::ModifyCtorSlot2);
    let ctor_err =
        run_check(&mod_ctor, &constants).expect_err("constructor modifying slot 2 must refuse");
    assert!(ctor_err.contains("slots (0, 1, 2)"), "{ctor_err}");

    // Mutating $VALUES in <clinit> must refuse.
    let mut_values = build_jdk8_simple_enum(Jdk8EnumMutation::MutateValuesInClinit);
    let mut_err =
        run_check(&mut_values, &constants).expect_err("mutating $VALUES in <clinit> must refuse");
    assert!(mut_err.contains("<clinit>"), "{mut_err}");

    // Returning uncloned $VALUES from values() must refuse.
    let uncloned = build_jdk8_simple_enum(Jdk8EnumMutation::UnclonedValues);
    let uncloned_err = run_check(&uncloned, &constants).expect_err("uncloned values() must refuse");
    assert!(uncloned_err.contains("public values()"), "{uncloned_err}");
}

#[test]
fn jdk8_custom_ctor_chained_ctor_and_constant_subclass_enums_are_proved() {
    // Custom + chained constructors on Enum `Custom`:
    //   X(10, "x") -> Custom.<init>(String, int, int, String)V -> Enum.<init>(String, int)V
    //   Y(20)      -> Custom.<init>(String, int, int)V -> Custom.<init>(String, int, int, String)V
    let mut cp = MiniCp::new();
    let code_u = cp.utf8(b"Code");
    let this_c = cp.class(b"Custom");
    let super_c = cp.class(b"java/lang/Enum");
    let arr_c = cp.class(b"[LCustom;");
    let x_s = cp.string(b"X");
    let y_s = cp.string(b"Y");
    let arg_s = cp.string(b"x");
    let def_s = cp.string(b"def");
    let x_f = cp.fieldref(this_c, b"X", b"LCustom;");
    let y_f = cp.fieldref(this_c, b"Y", b"LCustom;");
    let n_f = cp.fieldref(this_c, b"n", b"I");
    let s_f = cp.fieldref(this_c, b"s", b"Ljava/lang/String;");
    let values_f = cp.fieldref(this_c, b"$VALUES", b"[LCustom;");
    let enum_init = cp.methodref(super_c, b"<init>", b"(Ljava/lang/String;I)V");
    let init4 = cp.methodref(
        this_c,
        b"<init>",
        b"(Ljava/lang/String;IILjava/lang/String;)V",
    );
    let init3 = cp.methodref(this_c, b"<init>", b"(Ljava/lang/String;II)V");
    let arr_clone = cp.methodref(arr_c, b"clone", b"()Ljava/lang/Object;");
    let f_x = cp.utf8(b"X");
    let f_y = cp.utf8(b"Y");
    let d_custom = cp.utf8(b"LCustom;");
    let f_n = cp.utf8(b"n");
    let d_i = cp.utf8(b"I");
    let f_s = cp.utf8(b"s");
    let d_str = cp.utf8(b"Ljava/lang/String;");
    let f_vals = cp.utf8(b"$VALUES");
    let d_arr = cp.utf8(b"[LCustom;");
    let m_clinit = cp.utf8(b"<clinit>");
    let d_void = cp.utf8(b"()V");
    let m_init = cp.utf8(b"<init>");
    let d_init4 = cp.utf8(b"(Ljava/lang/String;IILjava/lang/String;)V");
    let d_init3 = cp.utf8(b"(Ljava/lang/String;II)V");
    let m_values = cp.utf8(b"values");
    let d_values = cp.utf8(b"()[LCustom;");

    let mut init4_code = vec![0x2a, 0x2b, 0x1c]; // aload_0; aload_1; iload_2
    push_u16_op(&mut init4_code, 0xb7, enum_init);
    init4_code.extend_from_slice(&[0x2a, 0x1d]); // aload_0; iload_3
    push_u16_op(&mut init4_code, 0xb5, n_f); // putfield n
    init4_code.extend_from_slice(&[0x2a, 0x19, 4]); // aload_0; aload 4
    push_u16_op(&mut init4_code, 0xb5, s_f); // putfield s
    init4_code.push(0xb1);

    let mut init3_code = vec![0x2a, 0x2b, 0x1c, 0x1d]; // aload_0; aload_1; iload_2; iload_3
    push_ldc(&mut init3_code, def_s);
    push_u16_op(&mut init3_code, 0xb7, init4);
    init3_code.push(0xb1);

    let mut values_code = Vec::new();
    push_u16_op(&mut values_code, 0xb2, values_f);
    push_u16_op(&mut values_code, 0xb6, arr_clone);
    push_u16_op(&mut values_code, 0xc0, arr_c);
    values_code.push(0xb0);

    let mut clinit_code = Vec::new();
    push_u16_op(&mut clinit_code, 0xbb, this_c);
    clinit_code.push(0x59);
    push_ldc(&mut clinit_code, x_s);
    clinit_code.extend_from_slice(&[0x03, 0x10, 10]); // iconst_0; bipush 10
    push_ldc(&mut clinit_code, arg_s);
    push_u16_op(&mut clinit_code, 0xb7, init4);
    push_u16_op(&mut clinit_code, 0xb3, x_f);
    push_u16_op(&mut clinit_code, 0xbb, this_c);
    clinit_code.push(0x59);
    push_ldc(&mut clinit_code, y_s);
    clinit_code.extend_from_slice(&[0x04, 0x10, 20]); // iconst_1; bipush 20
    push_u16_op(&mut clinit_code, 0xb7, init3);
    push_u16_op(&mut clinit_code, 0xb3, y_f);
    clinit_code.push(0x05); // iconst_2
    push_u16_op(&mut clinit_code, 0xbd, this_c);
    clinit_code.extend_from_slice(&[0x59, 0x03]);
    push_u16_op(&mut clinit_code, 0xb2, x_f);
    clinit_code.push(0x53);
    clinit_code.extend_from_slice(&[0x59, 0x04]);
    push_u16_op(&mut clinit_code, 0xb2, y_f);
    clinit_code.push(0x53);
    push_u16_op(&mut clinit_code, 0xb3, values_f);
    clinit_code.push(0xb1);

    let custom_bytes = assemble_class(
        cp,
        0x4031,
        this_c,
        super_c,
        code_u,
        &[
            (0x4019, f_x, d_custom),
            (0x4019, f_y, d_custom),
            (0x0010, f_n, d_i),
            (0x0010, f_s, d_str),
            (0x101a, f_vals, d_arr),
        ],
        &[
            (0x0002, m_init, d_init4, 4, 5, init4_code, Vec::new()),
            (0x0002, m_init, d_init3, 6, 4, init3_code, Vec::new()),
            (0x0009, m_values, d_values, 2, 0, values_code, Vec::new()),
            (0x0008, m_clinit, d_void, 7, 0, clinit_code, Vec::new()),
        ],
    );
    let custom_owner = JvmBytes::from_unicode("Custom");
    let clinit = fixture_method(&custom_bytes, "Custom", "<clinit>", "()V");
    let c4 = fixture_method(
        &custom_bytes,
        "Custom",
        "<init>",
        "(Ljava/lang/String;IILjava/lang/String;)V",
    );
    let c3 = fixture_method(&custom_bytes, "Custom", "<init>", "(Ljava/lang/String;II)V");
    let vals = fixture_method(&custom_bytes, "Custom", "values", "()[LCustom;");
    let mut budget = Budget::new(limits());
    crate::enumswitch::prove_enum_constant_ordinals(
        clinit.analysis.ir(),
        &[
            (&custom_owner, c4.analysis.ir()),
            (&custom_owner, c3.analysis.ir()),
        ],
        (None, vals.analysis.ir()),
        &custom_owner,
        &[b"X".to_vec(), b"Y".to_vec()],
        &JvmBytes::from_unicode("$VALUES"),
        &mut budget,
    )
    .expect("stays in budget")
    .expect("JDK 8 custom + chained constructor enum must prove");

    // Constant-subclass enum `Op` with `Op$1` -> `Op.<init>(String, int, String, Op$M)V` -> `Op.<init>(String, int, String)V` -> `Enum.<init>`
    let mut cp = MiniCp::new();
    let code_u = cp.utf8(b"Code");
    let op_c = cp.class(b"Op");
    let sub1_c = cp.class(b"Op$1");
    let super_c = cp.class(b"java/lang/Enum");
    let arr_c = cp.class(b"[LOp;");
    let add_s = cp.string(b"ADD");
    let plus_s = cp.string(b"+");
    let add_f = cp.fieldref(op_c, b"ADD", b"LOp;");
    let sym_f = cp.fieldref(op_c, b"sym", b"Ljava/lang/String;");
    let values_f = cp.fieldref(op_c, b"$VALUES", b"[LOp;");
    let enum_init = cp.methodref(super_c, b"<init>", b"(Ljava/lang/String;I)V");
    let op_priv = cp.methodref(op_c, b"<init>", b"(Ljava/lang/String;ILjava/lang/String;)V");
    let sub1_init = cp.methodref(
        sub1_c,
        b"<init>",
        b"(Ljava/lang/String;ILjava/lang/String;)V",
    );
    let arr_clone = cp.methodref(arr_c, b"clone", b"()Ljava/lang/Object;");
    let f_add = cp.utf8(b"ADD");
    let d_op = cp.utf8(b"LOp;");
    let f_sym = cp.utf8(b"sym");
    let d_str = cp.utf8(b"Ljava/lang/String;");
    let f_vals = cp.utf8(b"$VALUES");
    let d_arr = cp.utf8(b"[LOp;");
    let m_clinit = cp.utf8(b"<clinit>");
    let d_void = cp.utf8(b"()V");
    let m_init = cp.utf8(b"<init>");
    let d_priv = cp.utf8(b"(Ljava/lang/String;ILjava/lang/String;)V");
    let d_bridge = cp.utf8(b"(Ljava/lang/String;ILjava/lang/String;LOp$M;)V");
    let m_values = cp.utf8(b"values");
    let d_values = cp.utf8(b"()[LOp;");

    let mut priv_code = vec![0x2a, 0x2b, 0x1c];
    push_u16_op(&mut priv_code, 0xb7, enum_init);
    priv_code.extend_from_slice(&[0x2a, 0x2d]); // aload_0; aload_3
    push_u16_op(&mut priv_code, 0xb5, sym_f);
    priv_code.push(0xb1);

    let mut bridge_code = vec![0x2a, 0x2b, 0x1c, 0x2d];
    push_u16_op(&mut bridge_code, 0xb7, op_priv);
    bridge_code.push(0xb1);

    let mut values_code = Vec::new();
    push_u16_op(&mut values_code, 0xb2, values_f);
    push_u16_op(&mut values_code, 0xb6, arr_clone);
    push_u16_op(&mut values_code, 0xc0, arr_c);
    values_code.push(0xb0);

    let mut clinit_code = Vec::new();
    push_u16_op(&mut clinit_code, 0xbb, sub1_c);
    clinit_code.push(0x59);
    push_ldc(&mut clinit_code, add_s);
    clinit_code.push(0x03); // iconst_0
    push_ldc(&mut clinit_code, plus_s);
    push_u16_op(&mut clinit_code, 0xb7, sub1_init);
    push_u16_op(&mut clinit_code, 0xb3, add_f);
    clinit_code.push(0x04); // iconst_1
    push_u16_op(&mut clinit_code, 0xbd, op_c);
    clinit_code.extend_from_slice(&[0x59, 0x03]);
    push_u16_op(&mut clinit_code, 0xb2, add_f);
    clinit_code.push(0x53);
    push_u16_op(&mut clinit_code, 0xb3, values_f);
    clinit_code.push(0xb1);

    let op_bytes = assemble_class(
        cp,
        0x4421,
        op_c,
        super_c,
        code_u,
        &[
            (0x4019, f_add, d_op),
            (0x0010, f_sym, d_str),
            (0x101a, f_vals, d_arr),
        ],
        &[
            (0x0002, m_init, d_priv, 4, 4, priv_code, Vec::new()),
            (0x1000, m_init, d_bridge, 5, 5, bridge_code, Vec::new()),
            (0x0009, m_values, d_values, 2, 0, values_code, Vec::new()),
            (0x0008, m_clinit, d_void, 6, 0, clinit_code, Vec::new()),
        ],
    );

    let mut sub_cp = MiniCp::new();
    let sub_code_u = sub_cp.utf8(b"Code");
    let sub_this = sub_cp.class(b"Op$1");
    let sub_super = sub_cp.class(b"Op");
    let op_bridge_ref = sub_cp.methodref(
        sub_super,
        b"<init>",
        b"(Ljava/lang/String;ILjava/lang/String;LOp$M;)V",
    );
    let sub_init_n = sub_cp.utf8(b"<init>");
    let sub_init_d = sub_cp.utf8(b"(Ljava/lang/String;ILjava/lang/String;)V");
    let mut sub_init_code = vec![0x2a, 0x2b, 0x1c, 0x2d, 0x01]; // aload_0; aload_1; iload_2; aload_3; aconst_null
    push_u16_op(&mut sub_init_code, 0xb7, op_bridge_ref);
    sub_init_code.push(0xb1);
    let sub1_bytes = assemble_class(
        sub_cp,
        0x0030,
        sub_this,
        sub_super,
        sub_code_u,
        &[],
        &[(
            0x0000,
            sub_init_n,
            sub_init_d,
            6,
            4,
            sub_init_code,
            Vec::new(),
        )],
    );

    let op_owner = JvmBytes::from_unicode("Op");
    let sub1_owner = JvmBytes::from_unicode("Op$1");
    let op_clinit = fixture_method(&op_bytes, "Op", "<clinit>", "()V");
    let op_priv_f = fixture_method(
        &op_bytes,
        "Op",
        "<init>",
        "(Ljava/lang/String;ILjava/lang/String;)V",
    );
    let op_bridge_f = fixture_method(
        &op_bytes,
        "Op",
        "<init>",
        "(Ljava/lang/String;ILjava/lang/String;LOp$M;)V",
    );
    let op_vals_f = fixture_method(&op_bytes, "Op", "values", "()[LOp;");
    let sub1_init_f = fixture_method(
        &sub1_bytes,
        "Op$1",
        "<init>",
        "(Ljava/lang/String;ILjava/lang/String;)V",
    );
    let mut budget = Budget::new(limits());
    crate::enumswitch::prove_enum_constant_ordinals(
        op_clinit.analysis.ir(),
        &[
            (&sub1_owner, sub1_init_f.analysis.ir()),
            (&op_owner, op_bridge_f.analysis.ir()),
            (&op_owner, op_priv_f.analysis.ir()),
        ],
        (None, op_vals_f.analysis.ir()),
        &op_owner,
        &[b"ADD".to_vec()],
        &JvmBytes::from_unicode("$VALUES"),
        &mut budget,
    )
    .expect("stays in budget")
    .expect("JDK 8 constant-subclass enum with synthetic bridge constructor must prove");
}

#[test]
fn switch_map_helper_refuses_non_empty_catch_and_non_nosuchfielderror_handlers() {
    for (catch_class, extra_catch_body, label) in [
        (
            b"java/lang/NoSuchFieldError".as_slice(),
            true,
            "non-empty catch body",
        ),
        (
            b"java/lang/Exception".as_slice(),
            false,
            "Exception handler",
        ),
        (
            b"java/lang/Throwable".as_slice(),
            false,
            "Throwable handler",
        ),
        (
            b"java/lang/LinkageError".as_slice(),
            false,
            "LinkageError handler",
        ),
    ] {
        let mut cp = MiniCp::new();
        let code_u = cp.utf8(b"Code");
        let helper_c = cp.class(b"Host$1");
        let obj_c = cp.class(b"java/lang/Object");
        let enum_c = cp.class(b"Color");
        let catch_c = cp.class(catch_class);
        let values_m = cp.methodref(enum_c, b"values", b"()[LColor;");
        let ordinal_m = cp.methodref(enum_c, b"ordinal", b"()I");
        let table_f = cp.fieldref(helper_c, b"$SwitchMap$Color", b"[I");
        let a_f = cp.fieldref(enum_c, b"A", b"LColor;");
        let f_table = cp.utf8(b"$SwitchMap$Color");
        let d_int_arr = cp.utf8(b"[I");
        let m_clinit = cp.utf8(b"<clinit>");
        let d_void = cp.utf8(b"()V");
        let nop_m = cp.methodref(helper_c, b"sideEffect", b"()V");

        let mut code = Vec::new();
        push_u16_op(&mut code, 0xb8, values_m); // 0: invokestatic Color.values
        code.push(0xbe); // 3: arraylength
        code.extend_from_slice(&[0xbc, 10]); // 4: newarray int
        push_u16_op(&mut code, 0xb3, table_f); // 6: putstatic $SwitchMap$Color
        let start = u16::try_from(code.len()).unwrap(); // 9
        push_u16_op(&mut code, 0xb2, table_f); // getstatic table
        push_u16_op(&mut code, 0xb2, a_f); // getstatic Color.A
        push_u16_op(&mut code, 0xb6, ordinal_m); // invokevirtual ordinal
        code.push(0x04); // iconst_1
        code.push(0x4f); // iastore
        let end = u16::try_from(code.len()).unwrap();
        let goto_offset: i16 = if extra_catch_body { 7 } else { 4 };
        code.push(0xa7);
        code.extend_from_slice(&goto_offset.to_be_bytes());
        let handler = u16::try_from(code.len()).unwrap();
        code.push(0x4b); // astore_0
        if extra_catch_body {
            push_u16_op(&mut code, 0xb8, nop_m); // non-empty catch body!
        }
        code.push(0xb1); // return

        let helper_bytes = assemble_class(
            cp,
            0x1020,
            helper_c,
            obj_c,
            code_u,
            &[(0x1018, f_table, d_int_arr)],
            &[(
                0x0008,
                m_clinit,
                d_void,
                3,
                1,
                code,
                vec![(start, end, handler, catch_c)],
            )],
        );
        let helper_fixture = fixture(&helper_bytes, "Host$1");
        let mut budget = Budget::new(limits());
        let res = crate::enumswitch::prove_enum_switch_map_initializer(
            helper_fixture.analysis.ir(),
            b"Host$1",
            b"$SwitchMap$Color",
            &JvmBytes::from_unicode("Color"),
            &[b"A".to_vec(), b"B".to_vec()],
            &[1],
            &mut budget,
        )
        .expect("stays in budget");
        assert!(
            res.is_err(),
            "{label} MUST refuse enum switch map proof, got {res:?}"
        );
    }
}
