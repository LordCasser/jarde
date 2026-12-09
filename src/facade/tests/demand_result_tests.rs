use super::*;
use jarde_java::class_unit::channels::source_proof::RecoveryHeaders;
use jarde_reader::budget::BudgetDimension;
use jarde_reader::view::{LoadDomain, LoadRoot, PhysicalView, RuntimeView};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

thread_local! {
    static FAMILY_STOP: std::cell::RefCell<Option<(&'static str, Option<jarde_reader::budget::UsageSnapshot>)>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn at_family_boundary(stage: &str, report: &mut ClassSourceReport, budget: &mut Budget) {
    FAMILY_STOP.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some((requested, stop_usage)) = slot.as_mut() else {
            return;
        };
        if *requested != stage || stop_usage.is_some() {
            return;
        }
        // 在真实阶段交接处触发一次实际拒绝的计费；不更换预算或伪造执行报告。
        let remaining = budget.limits().ir_items - budget.usage().ir_items;
        let error = budget
            .charge(CountedBudgetDimension::IrItems, remaining + 1)
            .unwrap_err();
        merge_execution(&mut report.execution, stop_execution(&error, budget));
        *stop_usage = Some(budget.usage());
    });
}

#[test]
fn every_family_boundary_stops_before_starting_a_later_body_or_projection() {
    const JAR: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/fam.jar"
    );
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(JAR.to_vec()), &mut budget())
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("N1"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".into()),
        },
    };
    let run = |budget: &mut Budget| match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::essential(),
            budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("{other:?}"),
    };
    let control = run(&mut budget());
    assert!(matches!(
        control.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(control.text.contains("class Stat") && control.text.contains("class Inner"));
    for stage in [
        "member-prepared",
        "member-projected",
        "enum-prepared",
        "enum-projected",
        "annotation-prepared",
        "annotation-projected",
        "static-prepared",
        "instance-attempt",
        "fold-projected",
        "pool-rerun",
    ] {
        FAMILY_STOP.with(|slot| *slot.borrow_mut() = Some((stage, None)));
        let mut ledger = budget();
        let report = run(&mut ledger);
        let before = FAMILY_STOP
            .with(|slot| slot.borrow_mut().take().unwrap().1)
            .expect(stage);
        let after = ledger.usage();
        assert!(
            matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::IrItems
                    },
                    ..
                }
            ),
            "{stage}"
        );
        assert_eq!(after.method_bodies, before.method_bodies, "{stage}");
        assert_eq!(after.class_headers, before.class_headers, "{stage}");
        assert_eq!(after.ir_items, before.ir_items, "{stage}");
        assert_eq!(after.analysis_steps, before.analysis_steps, "{stage}");
        assert_eq!(after.read_bytes, before.read_bytes, "{stage}");
    }
}

#[test]
fn pool_spelled_structural_rerun_stops_before_the_next_candidate_body() {
    const RF_JAR: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-04/nested-class-literal-patrol/residual-boundary/fixture/rf.jar"
    );

    fn rf_fixture() -> (
        Vec<ArtifactSnapshot>,
        ResolutionEnvironment,
        ClassSourceReport,
    ) {
        let snapshot = Engine::new()
            .open(ArtifactInput::bytes(RF_JAR.to_vec()), &mut budget())
            .unwrap();
        let content = vec![snapshot.clone()];
        let request = ClassSourceRequest {
            source_target: crate::SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal("RF"),
            },
            environment: EnvironmentRequest {
                snapshot: snapshot.id().clone(),
                scope: PhysicalScope::SnapshotAll,
                policy: EnvironmentPolicy::PlainJar,
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                loader: LoaderId("app".into()),
            },
        };
        let environment = request.environment.build(&content).unwrap();
        let report = match Engine::new()
            .class_source(&content, &request, &mut budget())
            .unwrap()
        {
            OperationOutcome::Performed(report) => report,
            other => panic!("RF fixture yields one class source report: {other:?}"),
        };
        (content, environment, report)
    }

    fn screen_every_recovered_body(report: &mut ClassSourceReport) -> usize {
        // This is deliberately only the candidate screen's input. It is not claimed as RF's
        // recovered source, class-file evidence, or a behavioral oracle. Keep the physical
        // method table and every identity untouched; only replace each recovered report's
        // text so the private screen selects all recovered bodies.
        let mut count = 0;
        for method in &mut report.methods {
            if let class_source::ClassSourceOutcome::Recovered { report: body, .. } =
                &mut method.outcome
            {
                body.text = "RF$Inner.class.getSimpleName()".to_owned();
                count += 1;
            }
        }
        count
    }

    let (content, environment, mut fixture_report) = rf_fixture();
    let candidate_count = screen_every_recovered_body(&mut fixture_report);
    assert!(
        candidate_count >= 2,
        "RF has multiple recovered physical methods"
    );
    let nested_members = ["RF$Inner".to_owned()];
    let evidence = RecoveryEvidenceRequest::essential();

    // Control: with the ordinary budget, the same real method table and screen input reach
    // more than one rerun body. This proves the stop case below would otherwise have another
    // candidate to visit.
    let mut control_report = fixture_report.clone();
    let mut control_budget = budget();
    let control_before = control_budget.usage().method_bodies;
    rerun_pool_spelled_structural_reads(
        &content,
        &environment,
        &evidence,
        &mut control_report,
        &nested_members,
        &mut ClassModificationPlan::new(),
        &mut control_budget,
    )
    .unwrap();
    let control_rerun_bodies = control_budget.usage().method_bodies - control_before;
    assert!(
        control_rerun_bodies >= 2,
        "full-budget control must run at least two screened candidates, got {control_rerun_bodies}"
    );

    // An empty IR-item budget lets the first candidate's analysis begin and then stop. Leave
    // MethodBodies roomy so a second candidate would be observable as another charged body.
    let mut stopped_report = fixture_report.clone();
    let mut stopped_budget = budget();
    let mut limits = stopped_budget.limits().clone();
    limits.ir_items = 0;
    limits.method_bodies = 8;
    stopped_budget = Budget::new(limits);
    let stopped_before = stopped_budget.usage().method_bodies;
    let result = rerun_pool_spelled_structural_reads(
        &content,
        &environment,
        &evidence,
        &mut stopped_report,
        &nested_members,
        &mut ClassModificationPlan::new(),
        &mut stopped_budget,
    );
    result.unwrap();
    assert!(matches!(
        stopped_report.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::IrItems
            },
            ..
        }
    ));
    assert_eq!(
        stopped_budget.usage().method_bodies - stopped_before,
        1,
        "after the first analysis stops, no second candidate body may be decoded"
    );
    // 分析可完成、仅 Java 发射停止，仍必须在下一个物理方法之前返回。
    let mut output_report = fixture_report;
    let mut limits = budget().limits().clone();
    limits.output_bytes = 0;
    let mut output_budget = Budget::new(limits);
    rerun_pool_spelled_structural_reads(
        &content,
        &environment,
        &evidence,
        &mut output_report,
        &nested_members,
        &mut ClassModificationPlan::new(),
        &mut output_budget,
    )
    .unwrap();
    assert!(matches!(
        output_report.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        }
    ));
    assert_eq!(
        output_budget.usage().method_bodies,
        1,
        "恢复发射停止后不读第二个候选 Body"
    );
}

const HOLDER: &[u8] = include_bytes!("../../../tests/fixtures/p3-declaration/v8/Holder.class");
const BASE: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/BaseProbe.class");

fn budget() -> Budget {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    Budget::new(limits)
}
fn sample(base: &[&[u8]]) -> (ArtifactSnapshot, crate::ir::MethodAnalysisRequest) {
    sample_with_holder(HOLDER, b"value", base)
}

fn sample_with_holder(
    holder: &[u8],
    method_name: &[u8],
    base: &[&[u8]],
) -> (ArtifactSnapshot, crate::ir::MethodAnalysisRequest) {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in std::iter::once((b"Holder.class".as_slice(), holder)).chain(
            base.iter()
                .map(|data| (b"BaseProbe.class".as_slice(), *data)),
        ) {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(data).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        archive.finish().unwrap();
    }
    sample_named_jar(output.into_inner(), b"Holder", method_name, b"()I")
}

fn sample_named_jar(
    bytes: Vec<u8>,
    class_name: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
) -> (ArtifactSnapshot, crate::ir::MethodAnalysisRequest) {
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(bytes), &mut budget())
        .unwrap();
    let listing = Engine::new()
        .list_class_declarations(&snapshot, &PhysicalScope::SnapshotAll, &mut budget())
        .unwrap();
    let definition = listing
        .items
        .iter()
        .find(|item| item.declaration.this_class.raw().0 == class_name)
        .unwrap()
        .definition
        .clone();
    let domain = LoadDomain {
        loader: LoaderId("app".into()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::Container {
            origin: ContainerOrigin {
                snapshot: snapshot.id().clone(),
                root_container: ContainerId("root".into()),
                steps: Vec::new(),
            },
            prefix: ArchiveNameBytes(Vec::new()),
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
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            load_domain: domain.clone(),
        },
        domains: vec![domain],
        providers: Vec::new(),
    };
    (
        snapshot,
        crate::ir::MethodAnalysisRequest {
            environment,
            method: PhysicalMethodId {
                owner: definition,
                name: JvmBytes(method_name.to_vec()),
                descriptor: JvmBytes(descriptor.to_vec()),
            },
            stages: AnalysisStage::ALL.to_vec(),
        },
    )
}
/// The typed refusal of a request that disagrees with the analysis it claims to present.
#[track_caller]
fn refused_as_inconsistent(
    analyzed: &jarde_jvm::method_ir::MethodIrAnalysis,
    request: jarde_java::RecoveryRequest<'_>,
) {
    match jarde_java::VerifiedRecoveryRequest::try_from_analysis(analyzed, request) {
        Ok(_) => panic!("a request that disagrees with its analysis must be refused"),
        Err(jarde_reader::error::Error::Unsupported { code, .. }) => {
            assert_eq!(code, "jre_recovery_inputs_inconsistent");
        }
        Err(error) => panic!("unexpected refusal: {error:?}"),
    }
}
#[test]
fn selected_recovery_rejects_mixed_payload_facts_subject_runtime_and_member_owner() {
    let (snapshot, analysis_request) = sample(&[BASE]);
    let analyzed =
        jarde_jvm::analyze_method_ir(slice::from_ref(&snapshot), &analysis_request, &mut budget())
            .unwrap();
    let facts = recovery_facts(
        analyzed.ir().declaration(),
        analyzed.ir().code(),
        &analysis_request.method,
    );
    let base = jarde_java::RecoveryRequest::new(
        analyzed.ir(),
        &facts,
        crate::SourceTarget::JAVA_8,
        analysis_request.environment.runtime.profile.clone(),
    )
    .with_subject(jarde_java::ArtifactSubject::new(
        analyzed.report().method.clone(),
        None,
        analyzed.report().environment_identity.clone(),
    ));
    jarde_java::VerifiedRecoveryRequest::try_from_analysis(&analyzed, base.clone()).unwrap();
    let method = facts.method();
    let different_methods = [
        jarde_java::MethodFacts::new("wrong", method.descriptor(), method.parameters())
            .with_access_flags(method.access_flags().unwrap())
            .with_declaring_class(method.declaring_class().unwrap().clone()),
        jarde_java::MethodFacts::new(method.name(), "()J", method.parameters())
            .with_access_flags(method.access_flags().unwrap())
            .with_declaring_class(method.declaring_class().unwrap().clone()),
        jarde_java::MethodFacts::new(method.name(), method.descriptor(), method.parameters() + 1)
            .with_access_flags(method.access_flags().unwrap())
            .with_declaring_class(method.declaring_class().unwrap().clone()),
        method
            .clone()
            .with_access_flags(method.access_flags().unwrap() ^ 0x0008),
        method
            .clone()
            .with_declaring_class(jarde_java::DeclaringClass::new("AnotherClass", 0x20)),
    ];
    for method in different_methods {
        let wrong = jarde_java::RecoveryFacts::new(method);
        let mut request = base.clone();
        request.facts = &wrong;
        refused_as_inconsistent(&analyzed, request);
    }
    let mut wrong_subject = analyzed.report().method.clone();
    wrong_subject.name = JvmBytes(b"other".to_vec());
    let request = base.clone().with_subject(jarde_java::ArtifactSubject::new(
        wrong_subject,
        None,
        analyzed.report().environment_identity.clone(),
    ));
    refused_as_inconsistent(&analyzed, request);
    let mut request = base.clone();
    request.runtime_profile.java_release += 1;
    refused_as_inconsistent(&analyzed, request);
    let other =
        jarde_jvm::analyze_method_ir(slice::from_ref(&snapshot), &analysis_request, &mut budget())
            .unwrap();
    let mut request = base.clone();
    request.ir = other.ir();
    refused_as_inconsistent(&analyzed, request);
    let mut foreign = analyzed.report().method.clone();
    foreign.owner.class_bytes.digest.0.push('0');
    let members = jarde_java::ClassMembers::new(
        "Holder",
        vec![jarde_java::MemberBody::without_body(
            "Holder", foreign, 0x0008,
        )],
    );
    refused_as_inconsistent(&analyzed, base.with_members(&members));
}

#[test]
fn selected_recovery_binds_all_inner_class_row_fields_without_copying_the_table() {
    let (snapshot, request) = sample_named_jar(
        include_bytes!("../../../tests/fixtures/s1-body-type-names/member-dollar.jar").to_vec(),
        b"Client",
        b"classRef",
        b"()Ljava/lang/Class;",
    );
    let analyzed =
        jarde_jvm::analyze_method_ir(slice::from_ref(&snapshot), &request, &mut budget()).unwrap();
    let declaration = analyzed.ir().declaration().unwrap();
    let facts = recovery_facts(Some(declaration), analyzed.ir().code(), &request.method);
    let class = facts.method().declaring_class().unwrap();
    assert!(!class.inner_classes().is_empty());
    assert!(std::sync::Arc::ptr_eq(
        class.inner_classes(),
        declaration.inner_classes()
    ));
    let base = jarde_java::RecoveryRequest::new(
        analyzed.ir(),
        &facts,
        crate::SourceTarget::JAVA_8,
        request.environment.runtime.profile.clone(),
    );
    jarde_java::VerifiedRecoveryRequest::try_from_analysis(&analyzed, base.clone()).unwrap();
    for axis in 0..4 {
        let mut rows = class.inner_classes().to_vec();
        match axis {
            0 => rows[0].outer_class = Some(b"AnotherOuter".to_vec()),
            1 => rows[0].inner_name = Some(JvmBytes(b"AnotherInner".to_vec())),
            2 => rows[0].access_flags ^= 0x0008,
            _ => rows[0].class.push(b'X'),
        }
        let wrong = jarde_java::RecoveryFacts::new(
            facts
                .method()
                .clone()
                .with_declaring_class(class.clone().with_inner_classes(rows.into())),
        );
        let mut supplied = base.clone();
        supplied.facts = &wrong;
        refused_as_inconsistent(&analyzed, supplied);
    }
}

#[test]
fn selected_recovery_rejects_lossy_method_name_collisions() {
    let needle = b"\x01\x00\x05value";
    let positions: Vec<_> = HOLDER
        .windows(needle.len())
        .enumerate()
        .filter_map(|(i, bytes)| (bytes == needle).then_some(i))
        .collect();
    assert_eq!(positions.len(), 1);
    for raw in [vec![0xed, 0xa0, 0x81], vec![0xed, 0xa0, 0x82]] {
        let start = positions[0];
        let mut holder = HOLDER[..start + 1].to_vec();
        holder.extend_from_slice(&u16::try_from(raw.len()).unwrap().to_be_bytes());
        holder.extend_from_slice(&raw);
        holder.extend_from_slice(&HOLDER[start + needle.len()..]);
        let (snapshot, analysis_request) = sample_with_holder(&holder, &raw, &[BASE]);
        let analyzed = jarde_jvm::analyze_method_ir(
            slice::from_ref(&snapshot),
            &analysis_request,
            &mut budget(),
        )
        .unwrap();
        assert!(matches!(
            analyzed.report().execution,
            ExecutionReport::Complete { .. }
        ));
        let facts = recovery_facts(
            analyzed.ir().declaration(),
            analyzed.ir().code(),
            &analysis_request.method,
        );
        let request = jarde_java::RecoveryRequest::new(
            analyzed.ir(),
            &facts,
            crate::SourceTarget::JAVA_8,
            analysis_request.environment.runtime.profile.clone(),
        );
        jarde_java::VerifiedRecoveryRequest::try_from_analysis(&analyzed, request.clone()).unwrap();
        let method = facts.method();
        assert_eq!(method.raw_name(), &analysis_request.method.name);
        assert_eq!(method.raw_descriptor(), &analysis_request.method.descriptor);
        let other_raw = if raw[2] == 0x81 { 0x82 } else { 0x81 };
        let different = jarde_java::RecoveryFacts::new(
            jarde_java::MethodFacts::from_raw(
                JvmBytes(vec![0xed, 0xa0, other_raw]),
                method.raw_descriptor().clone(),
                method.parameters(),
            )
            .with_access_flags(method.access_flags().unwrap())
            .with_declaring_class(method.declaring_class().unwrap().clone()),
        );
        let mut wrong = request.clone();
        wrong.facts = &different;
        refused_as_inconsistent(&analyzed, wrong);
        let display_alias = jarde_java::RecoveryFacts::new(
            jarde_java::MethodFacts::new(method.name(), method.descriptor(), method.parameters())
                .with_access_flags(method.access_flags().unwrap())
                .with_declaring_class(method.declaring_class().unwrap().clone()),
        );
        assert_eq!(display_alias.method().name(), method.name());
        let mut wrong = request.clone();
        wrong.facts = &display_alias;
        // The exact diagnostic text must not authenticate as raw name bytes.
        refused_as_inconsistent(&analyzed, wrong);
        let forged = jarde_java::RecoveryFacts::new(
            jarde_java::MethodFacts::new(
                String::from_utf8_lossy(&raw),
                method.descriptor(),
                method.parameters(),
            )
            .with_access_flags(method.access_flags().unwrap())
            .with_declaring_class(method.declaring_class().unwrap().clone()),
        );
        let mut wrong = request.clone();
        wrong.facts = &forged;
        // Distinct raw method names must not authenticate through their lossy display.
        refused_as_inconsistent(&analyzed, wrong);
    }
}

fn demand(
    snapshot: &ArtifactSnapshot,
    request: &crate::ir::MethodAnalysisRequest,
    owner: &[u8],
    budget: &mut Budget,
) -> DependencyProofResult<DependencyResult<(jarde_jvm::resolver::ResolvedMemberRef, ConfirmedRead)>>
{
    resolve_dependency_proof_from(
        slice::from_ref(snapshot),
        &request.environment,
        jarde_java::class_unit::driver::DependencyBindingQuery {
            loader: &request.environment.runtime.load_domain.loader,
            enclosing: Some(&request.method),
            owner,
        },
        &mut ExecutionReport::Complete {
            usage: budget.usage(),
        },
        None,
        budget,
    )
}

#[test]
fn physical_dependency_results_distinguish_absence_ambiguity_damage_and_stop() {
    let (snapshot, request) = sample(&[]);
    assert!(matches!(
        demand(&snapshot, &request, b"Gone", &mut budget()).unwrap(),
        DependencyResult::Missing
    ));
    assert!(matches!(
        demand(&snapshot, &request, b"Holder", &mut budget()).unwrap(),
        DependencyResult::Found(_)
    ));
    let (snapshot, request) = sample(&[BASE, BASE]);
    assert!(matches!(
        demand(&snapshot, &request, b"BaseProbe", &mut budget()).unwrap(),
        DependencyResult::Ambiguous
    ));
    let (snapshot, request) = sample(&[b"\xca\xfe\xba\xbe"]);
    let mut shared = budget();
    assert!(matches!(
        demand(&snapshot, &request, b"BaseProbe", &mut shared).unwrap(),
        DependencyResult::Unknown
    ));
    assert!(
        matches!(
            demand(&snapshot, &request, b"Holder", &mut shared).unwrap(),
            DependencyResult::Found(_)
        ),
        "局部损坏不阻止独立需求"
    );
    let token = jarde_reader::budget::CancellationToken::new();
    let mut cancelled = Budget::with_cancellation_token(budget().limits().clone(), token.clone());
    token.cancel();
    assert!(demand(&snapshot, &request, b"Holder", &mut cancelled).is_err());
}

/// The port one method proof runs on: the same-run IR is its known class header.
fn header_port<'a>(
    content: &'a [ArtifactSnapshot],
    request: &'a crate::ir::MethodAnalysisRequest,
    analyzed: &'a jarde_jvm::method_ir::MethodIrAnalysis,
) -> crate::fact_port::FactPortImpl<'a> {
    crate::fact_port::FactPortImpl::open(
        content,
        &request.environment,
        Some(&request.method),
        Some(crate::fact_port::FactPortClass::Driver {
            ir: analyzed.ir(),
            read: None,
        }),
    )
    .unwrap()
}

#[test]
fn platform_absence_requires_clean_missing_in_the_effective_order() {
    // A provided or ambiguous name is not an absence. Neither stops the request, so the
    // independent absent name beside it still answers a clean Missing.
    for base in [vec![BASE], vec![BASE, BASE]] {
        let (snapshot, request) = sample(&base);
        let content = slice::from_ref(&snapshot);
        let analyzed = jarde_jvm::analyze_method_ir(content, &request, &mut budget()).unwrap();
        let mut headers = header_port(content, &request, &analyzed);
        let mut bounded = budget();
        assert!(
            !headers
                .platform_unprovided(b"BaseProbe", &mut bounded)
                .unwrap()
        );
        assert!(headers.platform_unprovided(b"Gone", &mut bounded).unwrap());
        let effects = headers.take_effects();
        assert!(effects.stop.is_none());
        assert!(matches!(
            effects.execution,
            Some(ExecutionReport::Complete { .. })
        ));
    }
    // A damaged candidate keeps its own typed stop. That stop is value-level: it does not
    // end the request, and the independent demand beside it still reaches a clean Missing.
    let (snapshot, request) = sample(&[b"\xca\xfe\xba\xbe"]);
    let content = slice::from_ref(&snapshot);
    let analyzed = jarde_jvm::analyze_method_ir(content, &request, &mut budget()).unwrap();
    let mut headers = header_port(content, &request, &analyzed);
    let mut bounded = budget();
    assert!(
        !headers
            .platform_unprovided(b"BaseProbe", &mut bounded)
            .unwrap()
    );
    assert!(headers.platform_unprovided(b"Gone", &mut bounded).unwrap());
    let effects = headers.take_effects();
    assert!(effects.stop.is_none());
    assert!(matches!(
        effects.execution,
        Some(ExecutionReport::Failed { .. })
    ));
    assert_eq!(bounded.usage().method_bodies, 0);
    // The header budget belongs to the whole request: its stop is request-level and the
    // port publishes it as the scope's own report.
    let (snapshot, request) = sample(&[BASE]);
    let content = slice::from_ref(&snapshot);
    let analyzed = jarde_jvm::analyze_method_ir(content, &request, &mut budget()).unwrap();
    let mut headers = header_port(content, &request, &analyzed);
    let mut bounded = budget();
    let mut limits = bounded.limits().clone();
    limits.class_headers = 0;
    bounded = Budget::new(limits);
    assert!(matches!(
        headers.platform_unprovided(b"BaseProbe", &mut bounded),
        Err(DependencyProofFailure::Report { .. })
    ));
    assert_eq!(bounded.usage().method_bodies, 0);
}

#[test]
fn s1_rejected_platform_candidate_keeps_its_selected_physical_input() {
    let (snapshot, request) = sample(&[BASE]);
    let listing = Engine::new()
        .list_class_declarations(&snapshot, &PhysicalScope::SnapshotAll, &mut budget())
        .unwrap();
    let expected = &listing
        .items
        .iter()
        .find(|item| item.declaration.this_class.raw().0 == b"BaseProbe")
        .unwrap()
        .definition;
    let content = slice::from_ref(&snapshot);
    let analyzed = jarde_jvm::analyze_method_ir(content, &request, &mut budget()).unwrap();
    let mut headers = header_port(content, &request, &analyzed);
    let mut bounded = budget();
    assert!(
        !headers
            .platform_unprovided(b"BaseProbe", &mut bounded)
            .unwrap()
    );
    let inputs = headers.take_effects().dependencies;
    assert!(
        inputs
            .iter()
            .any(|input| input.loader == LoaderId("app".into()) && &input.definition == expected),
        "a rejected platform contract still depended on the selected input"
    );
    assert_eq!(bounded.usage().method_bodies, 0);
    let original = inputs.clone();
    assert!(
        !headers
            .platform_unprovided(b"BaseProbe", &mut bounded)
            .unwrap()
    );
    assert_eq!(
        headers.take_effects().dependencies,
        original,
        "repeated demand must not duplicate dependency identities"
    );
    assert_eq!(bounded.usage().method_bodies, 0);
}

fn loader_chain_class(name: &[u8], parent: &[u8]) -> Vec<u8> {
    let mut bytes = 0xcafebabe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&5_u16.to_be_bytes());
    for (index, value) in [name, parent].into_iter().enumerate() {
        bytes.push(1);
        bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
        bytes.extend_from_slice(value);
        bytes.push(7);
        bytes.extend_from_slice(&(1 + index as u16 * 2).to_be_bytes());
    }
    for word in [0x0021_u16, 2, 4, 0, 0, 0, 0] {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    bytes
}

fn loader_chain_proof(child_middle_parent: &[u8], target_in_child: bool) -> bool {
    let (holder, mut request) = sample(&[]);
    let source = loader_chain_class(b"p/S", b"p/Mid");
    let parent_middle = loader_chain_class(b"p/Mid", b"p/T");
    let target = loader_chain_class(b"p/T", b"java/lang/Object");
    let child_middle = loader_chain_class(b"p/Mid", child_middle_parent);
    let jar = |entries: &[(&[u8], &[u8])]| {
        let mut output = Cursor::new(Vec::new());
        {
            let mut archive = ZipArchiveWriter::new(&mut output);
            for (name, data) in entries {
                let (mut entry, config) = archive
                    .new_file(EntryPath::verbatim(name.to_vec()))
                    .compression_method(CompressionMethod::new(0))
                    .start()
                    .unwrap();
                let mut writer = config.wrap(&mut entry);
                writer.write_all(data).unwrap();
                let (_, descriptor) = writer.finish().unwrap();
                entry.finish(descriptor).unwrap();
            }
            archive.finish().unwrap();
        }
        Engine::new()
            .open(ArtifactInput::bytes(output.into_inner()), &mut budget())
            .unwrap()
    };
    let parent_jar = jar(&[
        (b"p/S.class", &source),
        (b"p/Mid.class", &parent_middle),
        (b"p/T.class", &target),
    ]);
    let mut entries = vec![(b"p/Mid.class".as_slice(), child_middle.as_slice())];
    if target_in_child {
        entries.push((b"p/T.class", &target));
    }
    let child_jar = jar(&entries);
    let root = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".into()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let mut caller = request.environment.runtime.load_domain.clone();
    caller.parent_loader = Some(LoaderId("parent".into()));
    caller.delegation = DelegationPolicy::ChildFirst;
    caller.roots.push(root(&child_jar));
    let parent = LoadDomain {
        loader: LoaderId("parent".into()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![root(&parent_jar)],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let parent_loader = parent.loader.clone();
    request.environment.runtime.load_domain = caller.clone();
    request.environment.domains = vec![caller, parent];
    let content = vec![holder, parent_jar, child_jar];
    let analyzed = jarde_jvm::analyze_method_ir(&content, &request, &mut budget()).unwrap();
    assert!(matches!(
        analyzed.report().execution,
        ExecutionReport::Complete { .. }
    ));
    let mut headers = header_port(&content, &request, &analyzed);
    let mut proof_budget = budget();
    let proved = jarde_java::class_unit::channels::source_proof::proved_reference_widening(
        &request,
        b"p/S",
        b"p/T",
        &mut headers,
        &mut proof_budget,
    )
    .unwrap();
    println!(
        "child_middle_parent={:?} target_in_child={target_in_child} proved={proved}",
        String::from_utf8_lossy(child_middle_parent)
    );
    assert_eq!(
        proof_budget.usage().method_bodies,
        0,
        "header-only relation proof reads no method bodies"
    );
    // Each loader elects the target for itself. Identical bytes under two loaders remain
    // two runtime classes; a loader that delegates elects the parent's definition.
    let app_loader = &request.environment.runtime.load_domain.loader;
    let from_app = headers
        .selected_from(app_loader, b"p/T", &mut proof_budget)
        .unwrap()
        .found()
        .expect("the target is physical in the caller's order");
    let from_parent = headers
        .selected_from(&parent_loader, b"p/T", &mut proof_budget)
        .unwrap()
        .found()
        .expect("the target is physical in the parent's order");
    assert_eq!(from_parent.loader, parent_loader);
    if target_in_child {
        assert_eq!(from_app.loader, *app_loader);
        assert_ne!(from_app.definition, from_parent.definition);
        assert_eq!(
            from_app.definition.class_bytes, from_parent.definition.class_bytes,
            "the two elections hold identical class bytes"
        );
    } else {
        assert_eq!(from_app.loader, parent_loader);
        assert_eq!(from_app.definition, from_parent.definition);
    }
    assert_eq!(proof_budget.usage().method_bodies, 0);
    proved
}

#[test]
fn s1_defining_loader_follows_parent_edges_instead_of_child_shadow() {
    assert!(
        loader_chain_proof(b"java/lang/Object", false),
        "parent-defined S -> Mid -> T remains a valid relation despite app's Mid shadow"
    );
}

#[test]
fn s1_defining_loader_does_not_merge_parent_and_child_targets_with_identical_bytes() {
    assert!(
        !loader_chain_proof(b"p/T", true),
        "parent's T and app's identically named/physical T are distinct runtime classes"
    );
}

#[test]
fn s2a_parent_domain_uncertainty_does_not_authorize_platform_relations() {
    let (holder, base_request) = sample(&[]);
    let source = loader_chain_class(b"p/S", b"p/Mid");
    let middle = loader_chain_class(b"p/Mid", b"java/lang/RuntimeException");
    let mut archive_bytes = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut archive_bytes);
        for (name, data) in [
            (b"p/S.class".as_slice(), source.as_slice()),
            (b"p/Mid.class".as_slice(), middle.as_slice()),
        ] {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(data).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        archive.finish().unwrap();
    }
    let parent_snapshot = Engine::new()
        .open(
            ArtifactInput::bytes(archive_bytes.into_inner()),
            &mut budget(),
        )
        .unwrap();
    let root = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".into()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let dependency_state = |result: DependencyResult<ReferenceClassHeader>| match result {
        DependencyResult::Found(header) => format!("Found({:?})", header.loader),
        DependencyResult::Missing => "Missing".to_owned(),
        DependencyResult::Ambiguous => "Ambiguous".to_owned(),
        DependencyResult::Unknown => "Unknown".to_owned(),
    };
    for (
        case,
        parent_external,
        parent_transformation,
        grandparent_unknown,
        budget_stop,
        cancelled,
        expected,
    ) in [
        (
            "parent external override unknown",
            RuntimeUncertainty::Unknown,
            RuntimeUncertainty::None,
            false,
            false,
            false,
            Some(false),
        ),
        (
            "parent runtime transformation unknown",
            RuntimeUncertainty::None,
            RuntimeUncertainty::Unknown,
            false,
            false,
            false,
            Some(false),
        ),
        (
            "all domains clean",
            RuntimeUncertainty::None,
            RuntimeUncertainty::None,
            false,
            false,
            false,
            Some(true),
        ),
        (
            "grandparent external override unknown",
            RuntimeUncertainty::None,
            RuntimeUncertainty::None,
            true,
            false,
            false,
            Some(false),
        ),
        (
            "budget stop inside the platform relation proof",
            RuntimeUncertainty::None,
            RuntimeUncertainty::None,
            false,
            true,
            false,
            None,
        ),
        (
            "pre-cancelled platform proof",
            RuntimeUncertainty::None,
            RuntimeUncertainty::None,
            false,
            false,
            true,
            None,
        ),
    ] {
        let mut request = base_request.clone();
        let parent_loader = LoaderId("parent".into());
        let mut caller = request.environment.runtime.load_domain.clone();
        caller.parent_loader = Some(parent_loader.clone());
        caller.delegation = DelegationPolicy::ParentFirst;
        caller.external_override = RuntimeUncertainty::None;
        caller.runtime_transformation = RuntimeUncertainty::None;
        let parent = LoadDomain {
            loader: parent_loader.clone(),
            parent_loader: grandparent_unknown.then(|| LoaderId("grandparent".into())),
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![root(&parent_snapshot)],
            module_mode: ModuleMode::ClassPath,
            external_override: parent_external,
            runtime_transformation: parent_transformation,
        };
        let mut domains = vec![caller.clone(), parent.clone()];
        if grandparent_unknown {
            domains.push(LoadDomain {
                loader: LoaderId("grandparent".into()),
                parent_loader: None,
                delegation: DelegationPolicy::ParentFirst,
                roots: Vec::new(),
                module_mode: ModuleMode::ClassPath,
                external_override: RuntimeUncertainty::Unknown,
                runtime_transformation: RuntimeUncertainty::None,
            });
        }
        request.environment.runtime.load_domain = caller.clone();
        request.environment.domains = domains;
        let content = vec![holder.clone(), parent_snapshot.clone()];
        let analyzed = jarde_jvm::analyze_method_ir(&content, &request, &mut budget()).unwrap();
        // The relation proof runs on a pristine port, the way one method proof opens it.
        let mut headers = header_port(&content, &request, &analyzed);
        // The selected source and the platform rows are observed beside that proof, on a
        // port of their own, so the proof below pays for every demand it makes.
        let mut probe = header_port(&content, &request, &analyzed);
        let mut probe_budget = budget();
        let source_header = probe
            .selected_from(&parent.loader, b"p/S", &mut probe_budget)
            .unwrap()
            .found()
            .expect("the selected source class is physical in the parent domain");
        assert_eq!(source_header.loader, parent.loader, "{case}");
        let runtime_exception = dependency_state(
            probe
                .selected_from(
                    &parent.loader,
                    b"java/lang/RuntimeException",
                    &mut probe_budget,
                )
                .unwrap(),
        );
        let exception = dependency_state(
            probe
                .selected_from(&parent.loader, b"java/lang/Exception", &mut probe_budget)
                .unwrap(),
        );
        let throwable = dependency_state(
            probe
                .selected_from(&caller.loader, b"java/lang/Throwable", &mut probe_budget)
                .unwrap(),
        );
        // A budget stop is real only inside a proof that would otherwise finish: the full
        // cost is measured on a pristine port of the same shape and the recorded run gets
        // half of it. Nothing is warmed first. A clean Missing is re-elected by design, so
        // it is never a cached fixture premise of this case.
        let mut proof_budget = if budget_stop {
            let mut full = budget();
            let mut measured = header_port(&content, &request, &analyzed);
            assert!(
                jarde_java::class_unit::channels::source_proof::proved_reference_widening(
                    &request,
                    b"p/S",
                    b"java/lang/Throwable",
                    &mut measured,
                    &mut full,
                )
                .unwrap(),
                "{case}: the unbounded proof of this configuration completes"
            );
            let full_steps = full.usage().analysis_steps;
            assert!(
                full_steps >= 2,
                "{case}: the proof costs {full_steps} steps"
            );
            let mut limits = budget().limits().clone();
            limits.analysis_steps = full_steps / 2;
            Budget::new(limits)
        } else {
            budget()
        };
        let cancellation = if cancelled {
            let token = jarde_reader::budget::CancellationToken::new();
            token.cancel();
            Some(token)
        } else {
            None
        };
        if let Some(token) = cancellation {
            proof_budget = Budget::with_cancellation_token(proof_budget.limits().clone(), token);
        }
        let relation = jarde_java::class_unit::channels::source_proof::proved_reference_widening(
            &request,
            b"p/S",
            b"java/lang/Throwable",
            &mut headers,
            &mut proof_budget,
        );
        let stop = relation.as_ref().err().map(|error| format!("{error:?}"));
        // A stop that arose inside a demand is published as the scope's own report; one
        // that arose at a walk poll or charge is the error itself. Both restate the
        // budget's termination unchanged.
        let stop_execution_of = |failure: &DependencyProofFailure, budget: &Budget| match failure {
            DependencyProofFailure::Report { execution, .. } => execution.as_ref().clone(),
            DependencyProofFailure::Error(error) => stop_execution(error, budget),
        };
        match (expected, relation) {
            (Some(expected), Ok(proved)) => assert_eq!(proved, expected, "{case}"),
            (Some(expected), Err(error)) => {
                panic!("{case}: expected {expected}, got {error:?}")
            }
            (None, Err(error)) if budget_stop => assert!(
                matches!(
                    stop_execution_of(&error, &proof_budget),
                    ExecutionReport::Partial {
                        reason: TerminationReason::BudgetExceeded {
                            dimension: BudgetDimension::AnalysisSteps
                        },
                        ..
                    }
                ),
                "{case}: expected the original AnalysisSteps stop, got {error:?}"
            ),
            (None, Err(error)) if cancelled => assert!(
                matches!(
                    stop_execution_of(&error, &proof_budget),
                    ExecutionReport::Cancelled { .. }
                ),
                "{case}: expected the original cancellation stop, got {error:?}"
            ),
            (None, result) => panic!("{case}: expected original Stop, got {result:?}"),
        }
        let product = headers.take_effects();
        if expected.is_some() {
            assert!(
                product.stop.is_none(),
                "{case}: a decided relation leaves no request stop"
            );
            assert!(
                matches!(
                    product.execution,
                    None | Some(ExecutionReport::Complete { .. })
                ),
                "{case}: unexpected resolver stop: {:?}",
                product.execution
            );
        }
        let bodies = proof_budget.usage().method_bodies;
        let parent_uncertainty = (parent.external_override, parent.runtime_transformation);
        println!(
            "case={case} caller_uncertainty=(None,None) parent_uncertainty={parent_uncertainty:?} grandparent_unknown={grandparent_unknown} selected_source=(loader={:?}, definition={:?}) parent_RuntimeException={runtime_exception} parent_Exception={exception} caller_Throwable={throwable} stop={stop:?} body_count={bodies}",
            source_header.loader, source_header.definition,
        );
        assert_eq!(
            bodies, 0,
            "{case}: header-only relation proof reads no method bodies"
        );
        assert_eq!(
            probe_budget.usage().method_bodies,
            0,
            "{case}: the observed selections read no method bodies"
        );
    }
}

#[test]
fn s1_header_cache_separates_loaders_even_for_one_physical_definition_and_ir_owner() {
    use jarde_java::class_unit::channels::source_proof::RecoveryHeaders;
    let (snapshot, mut request) = sample(&[BASE]);
    let mut parent = request.environment.runtime.load_domain.clone();
    parent.loader = LoaderId("parent".into());
    let mut app = request.environment.runtime.load_domain.clone();
    app.parent_loader = Some(parent.loader.clone());
    app.delegation = DelegationPolicy::ChildFirst;
    request.environment.runtime.load_domain = app.clone();
    request.environment.domains = vec![app.clone(), parent.clone()];
    let analyzed =
        jarde_jvm::analyze_method_ir(slice::from_ref(&snapshot), &request, &mut budget()).unwrap();
    assert!(matches!(
        analyzed.report().execution,
        ExecutionReport::Complete { .. }
    ));
    let mut execution = ExecutionReport::Complete {
        usage: budget().usage(),
    };
    let mut headers = crate::fact_port::FactPortImpl::open(
        slice::from_ref(&snapshot),
        &request.environment,
        Some(&request.method),
        Some(crate::fact_port::FactPortClass::Driver {
            ir: analyzed.ir(),
            read: None,
        }),
    )
    .unwrap();
    for (owner, caller_reads) in [(b"BaseProbe".as_slice(), 1), (b"Holder".as_slice(), 0)] {
        // The caller's first election reads a class the IR does not own exactly once, and
        // answers the IR's own class from the header the same run already holds. Every later
        // demand below must then read nothing: facts held by one port are not read again.
        let mut caller_budget = budget();
        let _ = headers
            .selected_from(&app.loader, owner, &mut caller_budget)
            .unwrap()
            .found()
            .unwrap();
        assert_eq!(
            caller_budget.usage().class_headers,
            caller_reads,
            "{owner:?}: the caller's first election reads each physical header once at most"
        );
        let mut parent_budget = budget();
        let from_app = headers
            .selected_from(&app.loader, owner, &mut caller_budget)
            .unwrap()
            .found()
            .unwrap();
        assert_eq!(
            caller_budget.usage().class_headers,
            caller_reads,
            "{owner:?}: the same loader's repeated demand is served without a read"
        );
        let from_parent = headers
            .selected_from(&parent.loader, owner, &mut parent_budget)
            .unwrap()
            .found()
            .unwrap();
        assert_eq!(
            from_app.definition, from_parent.definition,
            "one physical definition is readable from both domains"
        );
        assert_ne!(from_app.loader, from_parent.loader);
        assert_eq!(from_app.loader, app.loader);
        assert_eq!(from_parent.loader, parent.loader);
        assert_eq!(
            parent_budget.usage().class_headers,
            0,
            "{owner:?}: another loader reuses the physical header this port already read"
        );
        assert!(
            parent_budget.usage().analysis_steps > 0,
            "a fresh parent binding still performs its own ordered search"
        );
        let mut limits = budget().limits().clone();
        limits.class_headers = 0;
        let mut cached_budget = Budget::new(limits);
        for loader in [&parent.loader, &app.loader] {
            let hit = headers
                .selected_from(loader, owner, &mut cached_budget)
                .unwrap()
                .found()
                .unwrap();
            assert_eq!(&hit.loader, loader);
        }
        assert_eq!(cached_budget.usage().class_headers, 0);
        assert_eq!(cached_budget.usage().method_bodies, 0);
    }
    let token = jarde_reader::budget::CancellationToken::new();
    token.cancel();
    let mut cancelled = Budget::with_cancellation_token(budget().limits().clone(), token);
    assert!(matches!(
        headers.selected_from(&parent.loader, b"Holder", &mut cancelled),
        Err(DependencyProofFailure::Report { execution, .. })
            if matches!(execution.as_ref(), ExecutionReport::Cancelled { .. })
    ));
    // Bridge admission has its own header memo and prepared-facts shortcut. Exercise
    // that consumer too: equal physical bytes do not make two defining loaders equal.
    let (binding, own_read) = demand(&snapshot, &request, b"Holder", &mut budget())
        .unwrap()
        .found()
        .unwrap();
    let mut bridge_cache = std::collections::BTreeMap::new();
    for owner in [b"BaseProbe".as_slice(), b"Holder".as_slice()] {
        let mut app_budget = budget();
        let from_app = bridge_admission_reference_header(
            slice::from_ref(&snapshot),
            jarde_java::class_unit::channels::synthetic_hide::BridgeHeaderLookup {
                environment: &request.environment,
                facts: &own_read.facts,
                definition: &binding.definition,
                loader: &app.loader,
                owner,
            },
            &mut bridge_cache,
            &mut execution,
            &mut app_budget,
        )
        .unwrap()
        .unwrap();
        let mut parent_budget = budget();
        let from_parent = bridge_admission_reference_header(
            slice::from_ref(&snapshot),
            jarde_java::class_unit::channels::synthetic_hide::BridgeHeaderLookup {
                environment: &request.environment,
                facts: &own_read.facts,
                definition: &binding.definition,
                loader: &parent.loader,
                owner,
            },
            &mut bridge_cache,
            &mut execution,
            &mut parent_budget,
        )
        .unwrap()
        .unwrap();
        assert_eq!(from_app.definition, from_parent.definition);
        assert_eq!(from_app.loader, app.loader);
        assert_eq!(from_parent.loader, parent.loader);
        if owner == b"Holder" {
            assert_eq!(app_budget.usage().class_headers, 0);
        }
        assert!(
            parent_budget.usage().class_headers > 0,
            "prepared caller facts must not answer a parent-loader bridge demand"
        );
        let mut limits = budget().limits().clone();
        limits.class_headers = 0;
        let mut cached_budget = Budget::new(limits);
        for loader in [&parent.loader, &app.loader] {
            let hit = bridge_admission_reference_header(
                slice::from_ref(&snapshot),
                jarde_java::class_unit::channels::synthetic_hide::BridgeHeaderLookup {
                    environment: &request.environment,
                    facts: &own_read.facts,
                    definition: &binding.definition,
                    loader,
                    owner,
                },
                &mut bridge_cache,
                &mut execution,
                &mut cached_budget,
            )
            .unwrap()
            .unwrap();
            assert_eq!(&hit.loader, loader);
        }
        assert_eq!(cached_budget.usage().class_headers, 0);
        assert_eq!(cached_budget.usage().method_bodies, 0);
    }
    assert_eq!(bridge_cache.len(), 4);
    let token = jarde_reader::budget::CancellationToken::new();
    token.cancel();
    let mut cancelled = Budget::with_cancellation_token(budget().limits().clone(), token);
    assert!(matches!(
        bridge_admission_reference_header(
            slice::from_ref(&snapshot),
            jarde_java::class_unit::channels::synthetic_hide::BridgeHeaderLookup {
                environment: &request.environment,
                facts: &own_read.facts,
                definition: &binding.definition,
                loader: &parent.loader,
                owner: b"Holder",
            },
            &mut bridge_cache,
            &mut execution,
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
}
