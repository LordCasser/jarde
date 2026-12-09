use super::*;

const BYTES: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/interface-field-initializers/forward-binding-exception-edge/forward-binding/ForwardProbe.class"
);

fn sample() -> (
    ClassSourceReport,
    ClassMemberFacts,
    jarde_java::report::ClassInitializerCandidates,
) {
    let mut budget = crate::task_budget(&[]).unwrap();
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(BYTES.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: jarde_java::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("ForwardProbe"),
        },
        environment: crate::EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: crate::EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".into()),
        },
    };
    let OperationOutcome::Performed(report) = engine
        .class_source(slice::from_ref(&snapshot), &request, &mut budget)
        .unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        report.initializer_proof,
        ClassSourceInitializerProof::Proved { .. }
    ));
    let caller = report
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"<clinit>")
        .unwrap()
        .item
        .identity
        .clone();
    let environment = request
        .environment
        .build(slice::from_ref(&snapshot))
        .unwrap();
    let analyzed = jarde_jvm::analyze_method_ir(
        slice::from_ref(&snapshot),
        &crate::ir::MethodAnalysisRequest {
            environment: environment.clone(),
            method: caller.clone(),
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .unwrap();
    let facts = recovery_facts(analyzed.ir().declaration(), analyzed.ir().code(), &caller);
    let recovered = jarde_java::report::recover_for_class_source(
        &jarde_java::RecoveryRequest::new(
            analyzed.ir(),
            &facts,
            jarde_java::SourceTarget::JAVA_8,
            environment.runtime.profile,
        ),
        &mut budget,
        jarde_java::report::ClassSourceOptions::default(),
        None,
    );
    let candidates = recovered.candidates.initializer.unwrap();
    let facts = jarde_reader::classfile::class_member_facts(BYTES, &mut budget).unwrap();
    (report, facts, candidates)
}

fn prove(
    report: &ClassSourceReport,
    facts: &ClassMemberFacts,
    candidates: &jarde_java::report::ClassInitializerCandidates,
) -> ClassSourceInitializerProof {
    prove_static_initializer_group(
        StaticInitializerGroupInput {
            declaration: report.declaration.as_ref().unwrap(),
            field_headers: &facts.fields,
            field_count: facts.field_count,
            fields_complete: true,
            source_fields: &report.fields,
            constant_value_spellable: &vec![true; facts.fields.len()],
            method_headers: &facts.methods,
            method_count: facts.method_count,
            methods_complete: true,
            source_methods: &report.methods,
            initializer_candidates: slice::from_ref(candidates),
        },
        &mut crate::task_budget(&[]).unwrap(),
    )
    .unwrap()
}

#[test]
fn exact_field_read_claims_reject_missing_duplicate_and_mismatched_facts() {
    let (report, facts, baseline) = sample();
    assert!(matches!(
        prove(&report, &facts, &baseline),
        ClassSourceInitializerProof::Proved { .. }
    ));
    for case in [
        "missing",
        "empty",
        "duplicate",
        "name",
        "descriptor",
        "owner",
        "bci",
        "instance",
    ] {
        let mut changed = baseline.clone();
        let write = changed
            .steps
            .iter_mut()
            .find_map(|step| match step {
                jarde_java::report::ClassInitializerStep::FieldWrite(write)
                    if write
                        .field_reads
                        .as_ref()
                        .is_some_and(|reads| !reads.is_empty()) =>
                {
                    Some(write)
                }
                _ => None,
            })
            .expect("the forward read owns one field@1 claim");
        match case {
            "missing" => write.field_reads = None,
            "empty" => write.field_reads.as_mut().unwrap().clear(),
            "duplicate" => {
                let claim = write.field_reads.as_ref().unwrap()[0].clone();
                write.field_reads.as_mut().unwrap().push(claim);
            }
            "name" => write.field_reads.as_mut().unwrap()[0].name = JvmBytes(b"OTHER".to_vec()),
            "descriptor" => {
                write.field_reads.as_mut().unwrap()[0].descriptor = JvmBytes(b"J".to_vec())
            }
            "owner" => write.field_reads.as_mut().unwrap()[0].owner = JvmBytes(b"Other".to_vec()),
            "bci" => write.field_reads.as_mut().unwrap()[0].bci = write.bci,
            "instance" => write.field_reads.as_mut().unwrap()[0].is_static = false,
            _ => unreachable!(),
        }
        let refused = prove(&report, &facts, &changed);
        assert!(
            matches!(&refused, ClassSourceInitializerProof::Refused { .. }),
            "{case}: {refused:?}"
        );
        println!("BR_CLAIM {case}: {refused:?}");
    }
    assert!(matches!(
        prove(&report, &facts, &baseline),
        ClassSourceInitializerProof::Proved { .. }
    ));
}

#[test]
fn late_static_write_mismatch_does_not_commit_an_already_emitted_initializer() {
    let (report, _, candidates) = sample();
    let mut proof = report.initializer_proof.clone();
    let ClassSourceInitializerProof::Proved { fields: proved } = &mut proof else {
        panic!()
    };
    assert_eq!(proved.len(), 2);
    proved[1].write_bci += 1;
    let mut fields = report.fields.clone();
    let original = fields.clone();
    let mut budget = crate::task_budget(&[]).unwrap();
    let result = project_static_initializer_group(
        &proof,
        jarde_java::names::SourceClassNames::default(),
        &mut fields,
        &report.methods,
        &[candidates],
        &mut budget,
    );
    assert!(matches!(
        result,
        Err(InitializerProjectionFailure::Refused(_))
    ));
    assert!(
        budget.usage().output_bytes > 0,
        "the first RHS really emitted before the late refusal"
    );
    assert_eq!(
        fields, original,
        "no declaration may be published from a rejected group"
    );
}
