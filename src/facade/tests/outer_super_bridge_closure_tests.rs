use super::*;
use jarde_reader::budget::{CancellationToken, Limits};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const FIXTURE: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/named-member-outer-receiver/variants/fixture.jar"
);
const EFFECTS_BASE: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/EffectsBase.class"
);
const EFFECTS_OUTER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects.class"
);
const EFFECTS_MEMBER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects$Member.class"
);

fn effects_jar() -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in [
            (b"EffectsBase.class".as_slice(), EFFECTS_BASE),
            (b"OuterSuperEffects.class".as_slice(), EFFECTS_OUTER),
            (b"OuterSuperEffects$Member.class".as_slice(), EFFECTS_MEMBER),
        ] {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        archive.finish().unwrap();
    }
    output.into_inner()
}

fn budget() -> Budget {
    Budget::new(Limits {
        input_bytes: u64::MAX,
        archive_entries: u64::MAX,
        entry_bytes: u64::MAX,
        read_bytes: u64::MAX,
        class_bytes: u64::MAX,
        attribute_bytes: u64::MAX,
        code_bytes: u64::MAX,
        result_items: u64::MAX,
        output_bytes: u64::MAX,
        class_headers: u64::MAX,
        method_bodies: u64::MAX,
        ir_items: u64::MAX,
        ir_edges: u64::MAX,
        analysis_steps: u64::MAX,
        normalization_clones: u64::MAX,
        nested_depth: u64::MAX,
        dependency_depth: u64::MAX,
        elapsed_millis: u64::MAX,
    })
}

fn family_report_for(jar: Vec<u8>, class: &str, all: bool) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = budget();
    let snapshot = engine.open(ArtifactInput::bytes(jar), &mut budget).unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: crate::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let evidence = if all {
        RecoveryEvidenceRequest::all()
    } else {
        RecoveryEvidenceRequest::essential()
    };
    match engine
        .class_source_with_evidence(&[snapshot], &request, &evidence, &mut budget)
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("Outer must resolve: {other:?}"),
    }
}

fn family_report(all: bool) -> ClassSourceReport {
    family_report_for(FIXTURE.to_vec(), "OuterReceiverCases", all)
}

#[test]
fn closed_bridge_projects_exact_outer_super_and_keeps_both_physical_methods() {
    let default = family_report(false);
    let all = family_report(true);
    assert_eq!(default.text, all.text);
    let class_source::ClassSourceMemberFamily::Prepared {
        projection: default_projection,
        ..
    } = &default.member_family
    else {
        panic!("default member relation must prepare");
    };
    let class_source::ClassSourceMemberFamily::Prepared {
        projection: all_projection,
        ..
    } = &all.member_family
    else {
        panic!("all-evidence member relation must prepare");
    };
    assert_eq!(default_projection, all_projection);
    let class_source::ClassSourceMemberFamily::Prepared {
        child, projection, ..
    } = &all.member_family
    else {
        panic!("frozen member relation must prepare");
    };
    let class_source::ClassSourceMemberProjection::Projected { derived } = projection else {
        panic!("frozen bridge family must project: {projection:?}");
    };
    assert!(
        all.text.contains("OuterReceiverCases.super.value()"),
        "{}",
        all.text
    );
    assert!(!all.text.contains("access$101("), "{}", all.text);
    let bridge = all
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"access$101")
        .expect("physical bridge report remains");
    let caller = child
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"compare")
        .expect("physical Member caller remains");
    let projected = derived
        .iter()
        .find(|item| item.kind == class_source::MemberFamilyDerivedKind::OuterSuperCall)
        .expect("derived call exists");
    assert_eq!(
        &all.text[projected.start..projected.end],
        "OuterReceiverCases.super.value"
    );
    assert!(projected.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
            if method == &caller.item.identity && *bci == 38)));
    assert!(projected.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
            if method == &bridge.item.identity && *bci == 1)));
    assert!(projected.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::OuterSuperTarget { method, owner, name, descriptor }
            if method.owner != bridge.item.identity.owner
                && method.name == *name
                && method.descriptor == *descriptor
                && owner.0 == b"ReceiverBase")));
}

#[test]
fn effectful_outer_super_arguments_project_in_evaluation_order() {
    let default = family_report_for(effects_jar(), "OuterSuperEffects", false);
    let all = family_report_for(effects_jar(), "OuterSuperEffects", true);
    assert_eq!(default.text, all.text);
    let class_source::ClassSourceMemberFamily::Prepared {
        projection: default_projection,
        ..
    } = &default.member_family
    else {
        panic!("default member relation must prepare");
    };
    let class_source::ClassSourceMemberFamily::Prepared {
        projection: all_projection,
        ..
    } = &all.member_family
    else {
        panic!("all-evidence member relation must prepare");
    };
    assert_eq!(default_projection, all_projection);
    let class_source::ClassSourceMemberFamily::Prepared {
        child, projection, ..
    } = &all.member_family
    else {
        panic!("effectful member relation must prepare");
    };
    let class_source::ClassSourceMemberProjection::Projected { derived } = projection else {
        panic!("effectful bridge family must project: {projection:?}");
    };
    assert!(
        all.text.contains("OuterSuperEffects.super.combine("),
        "{}",
        all.text
    );
    assert!(all.text.contains("tick(1, failFirst)"), "{}", all.text);
    assert!(all.text.contains("tick(2, false)"), "{}", all.text);
    assert_eq!(all.text.matches("tick(1, failFirst)").count(), 1);
    assert_eq!(all.text.matches("tick(2, false)").count(), 1);
    assert!(
        all.text.find("tick(1, failFirst)").unwrap() < all.text.find("tick(2, false)").unwrap()
    );
    assert!(!all.text.contains("access$001("), "{}", all.text);
    let bridge = all
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"access$001")
        .expect("physical bridge report remains");
    let caller = child
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"run")
        .expect("physical Member caller remains");
    let call = derived
        .iter()
        .find(|item| item.kind == class_source::MemberFamilyDerivedKind::OuterSuperCall)
        .expect("derived call exists");
    assert_eq!(
        &all.text[call.start..call.end],
        "OuterSuperEffects.super.combine"
    );
    assert!(call.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
            if method == &caller.item.identity && *bci == 14)));
    assert!(call.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
            if method == &bridge.item.identity && *bci == 3)));
    assert!(call.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::OuterSuperTarget { method, owner, name, descriptor }
            if method.name == *name && method.descriptor == *descriptor
                && owner.0 == b"EffectsBase" && name.0 == b"combine"
                && descriptor.0 == b"(II)I")));
    assert_eq!(
        derived
            .iter()
            .filter(
                |item| item.kind == class_source::MemberFamilyDerivedKind::HiddenOuterSuperBridge
            )
            .count(),
        1
    );
}

#[test]
fn exact_bridge_closure_requires_every_static_call_and_a_complete_scan() {
    let engine = Engine::new();
    let mut budget = budget();
    let snapshot = engine
        .open(ArtifactInput::bytes(FIXTURE.to_vec()), &mut budget)
        .unwrap();
    let request_environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: crate::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let root = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("OuterReceiverCases"),
                },
                environment: request_environment.clone(),
            },
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("Outer must resolve: {other:?}"),
    };
    let class_source::ClassSourceMemberFamily::Prepared { child, capture, .. } =
        &root.member_family
    else {
        panic!("frozen Outer member relation must prepare")
    };
    let class_source::ClassSourceMemberCapture::Proved { proof: capture } = capture else {
        panic!("frozen Member capture must be proved")
    };
    let environment = request_environment
        .build(std::slice::from_ref(&snapshot))
        .unwrap();
    let (outer_id, outer_read) = resolve_class_source_dependency_read_raw(
        std::slice::from_ref(&snapshot),
        &environment,
        None,
        b"OuterReceiverCases",
        ClassSourceContext::DIRECT,
        &mut ExecutionReport::Complete {
            usage: budget.usage(),
        },
        &mut budget,
    )
    .unwrap()
    .unwrap();
    assert_eq!(outer_id, root.class);
    let (parent_definition, parent_read) = resolve_class_source_dependency_read_raw(
        std::slice::from_ref(&snapshot),
        &environment,
        None,
        b"ReceiverBase",
        ClassSourceContext::DIRECT,
        &mut ExecutionReport::Complete {
            usage: budget.usage(),
        },
        &mut budget,
    )
    .unwrap()
    .unwrap();
    let bridge_id = root
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"access$101")
        .unwrap()
        .item
        .identity
        .clone();
    let analyzed = jarde_jvm::analyze_method_ir(
        std::slice::from_ref(&snapshot),
        &crate::ir::MethodAnalysisRequest {
            environment: environment.clone(),
            method: bridge_id.clone(),
            stages: MethodOperation::Analysis.stages().to_vec(),
        },
        &mut budget,
    )
    .unwrap();
    let bridge = jarde_java::class_unit::channels::nested_family::prove_outer_super_bridge(
        &outer_read.facts,
        &parent_read.facts,
        &parent_definition,
        &bridge_id,
        analyzed.ir(),
        &mut budget,
    )
    .unwrap()
    .unwrap();
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let closure = prove_outer_super_bridge_use_closure(
        std::slice::from_ref(&snapshot),
        &environment,
        &root,
        child,
        capture,
        &bridge,
        &mut execution,
        &mut budget,
    )
    .unwrap()
    .unwrap();
    assert_eq!(closure.calls.len(), 1);
    assert_eq!(closure.calls[0].call_bci, 38);
    assert_eq!(closure.calls[0].capture_read_bci, 35);
    assert_eq!(closure.calls[0].bridge, bridge);
    let class_source::ClassSourceMemberFamily::Prepared {
        projection: class_source::ClassSourceMemberProjection::Projected { derived },
        ..
    } = &root.member_family
    else {
        panic!("closed frozen family must project");
    };
    let call = derived
        .iter()
        .find(|item| item.kind == class_source::MemberFamilyDerivedKind::OuterSuperCall)
        .unwrap();
    assert!(call.anchors.iter().any(|anchor| matches!(anchor,
        class_source::MemberFamilyPhysicalAnchor::OuterSuperTarget { method, owner, name, descriptor }
            if method == &bridge.target_method
                && owner == &bridge.target_owner
                && name == &bridge.target_name
                && descriptor == &bridge.target_descriptor)));
    assert!(
        prove_outer_super_source_binding(
            std::slice::from_ref(&snapshot),
            &environment,
            &outer_read.facts,
            &parent_definition,
            &parent_read.facts,
            child,
            &jarde_java::class_unit::GenericSignatureDispositions::default(),
            &closure,
            ClassSourceContext::DIRECT,
            &mut execution,
            &mut budget,
        )
        .unwrap()
        .is_ok()
    );
    let mut overloaded_parent = parent_read.facts.clone();
    let mut overload = overloaded_parent
        .methods
        .iter()
        .find(|method| method.name.raw().0 == bridge.target_name.0)
        .unwrap()
        .clone();
    overload.descriptor = overloaded_parent
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>")
        .unwrap()
        .descriptor
        .clone();
    overloaded_parent.methods.push(overload);
    overloaded_parent.method_count += 1;
    assert!(
        prove_outer_super_source_binding(
            std::slice::from_ref(&snapshot),
            &environment,
            &outer_read.facts,
            &parent_definition,
            &overloaded_parent,
            child,
            &jarde_java::class_unit::GenericSignatureDispositions::default(),
            &closure,
            ClassSourceContext::DIRECT,
            &mut execution,
            &mut budget,
        )
        .unwrap()
        .is_err()
    );
    let mut wrong_target = bridge.clone();
    wrong_target.target_method.owner = root.class.clone();
    let mut wrong_closure = closure.clone();
    wrong_closure.bridge = wrong_target;
    assert!(
        prove_outer_super_source_binding(
            std::slice::from_ref(&snapshot),
            &environment,
            &outer_read.facts,
            &parent_definition,
            &parent_read.facts,
            child,
            &jarde_java::class_unit::GenericSignatureDispositions::default(),
            &wrong_closure,
            ClassSourceContext::DIRECT,
            &mut execution,
            &mut budget,
        )
        .unwrap()
        .is_err()
    );
    let direct_origin = [OriginMember::MethodPoint {
        method: closure.calls[0].caller.clone(),
        bci: 38,
    }];
    assert!(
        direct_member_bridge_invocation(
            jarde_java::port::CensusConsumer::Invocation,
            jarde_java::port::CensusOperation::InvokeStatic,
            &direct_origin,
            child,
        )
        .is_some()
    );
    for consumer in [
        jarde_java::port::CensusConsumer::Constant,
        jarde_java::port::CensusConsumer::Bootstrap,
    ] {
        assert!(
            direct_member_bridge_invocation(
                consumer,
                jarde_java::port::CensusOperation::InvokeStatic,
                &direct_origin,
                child,
            )
            .is_none()
        );
    }
    assert!(
        direct_member_bridge_invocation(
            jarde_java::port::CensusConsumer::Invocation,
            jarde_java::port::CensusOperation::InvokeStatic,
            &[OriginMember::MethodPoint {
                method: bridge_id.clone(),
                bci: 38
            }],
            child,
        )
        .is_none()
    );

    // The same physical scope contains `access$000(other)` as well as capture uses. An
    // accurate census of that helper cannot certify all its invocations as lexical Outer.
    let mut unproved_helper = bridge.clone();
    unproved_helper.bridge.name = JvmBytes(b"access$000".to_vec());
    unproved_helper.bridge.descriptor = JvmBytes(b"(LOuterReceiverCases;)I".to_vec());
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    assert!(
        prove_outer_super_bridge_use_closure(
            std::slice::from_ref(&snapshot),
            &environment,
            &root,
            child,
            capture,
            &unproved_helper,
            &mut execution,
            &mut budget,
        )
        .unwrap()
        .is_err()
    );

    let mut limits = self::budget().limits().clone();
    limits.analysis_steps = 0;
    let mut limited = Budget::new(limits);
    let mut execution = ExecutionReport::Complete {
        usage: limited.usage(),
    };
    let stopped = prove_outer_super_bridge_use_closure(
        std::slice::from_ref(&snapshot),
        &environment,
        &root,
        child,
        capture,
        &bridge,
        &mut execution,
        &mut limited,
    );
    assert!(matches!(
        stopped,
        Err(Error::BudgetExceeded { .. }) | Ok(Err(_))
    ));
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let mut cancelled =
        Budget::with_cancellation_token(self::budget().limits().clone(), cancellation);
    let mut execution = ExecutionReport::Complete {
        usage: cancelled.usage(),
    };
    assert!(matches!(
        prove_outer_super_bridge_use_closure(
            std::slice::from_ref(&snapshot),
            &environment,
            &root,
            child,
            capture,
            &bridge,
            &mut execution,
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
}
