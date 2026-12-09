use super::*;

fn method_reference(owner: &[u8], name: &[u8], descriptor: &[u8]) -> RawMethodReference {
    RawMethodReference {
        owner: jarde_reader::model::JvmBytes(owner.to_vec()),
        name: jarde_reader::model::JvmBytes(name.to_vec()),
        descriptor: jarde_reader::model::JvmBytes(descriptor.to_vec()),
    }
}

/// The scan keeps each ordinary call's own physical coordinate: the caller is the scan's member,
/// and the BCI, opcode, reference kind and the exact pool reference stay as the `Code` states
/// them. The P06 probe states the three shapes that a name-only census would merge — the
/// helper's own site, a same-named `(JJ)J` overload, and another owner's same-named member —
/// beside an `invokeinterface` and an `invokedynamic` that is not an ordinary call.
#[test]
fn scanned_calls_keep_their_exact_physical_coordinates() {
    let bytes: &[u8] =
        include_bytes!("../../../tests/fixtures/p3-lambda-direct-alias/v8/probe3/Owner.class");
    let budget = &mut crate::task_budget(&[]).unwrap();
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), budget)
        .unwrap();
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::SingleClass,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let resolved = environment.build(std::slice::from_ref(&snapshot)).unwrap();
    let OperationOutcome::Performed(report) = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("probe3/Owner"),
                },
                environment,
            },
            budget,
        )
        .unwrap()
    else {
        panic!("the probe class must be unique");
    };
    let mut scan_of = |name: &str, descriptor: &str| {
        let method = report
            .methods
            .iter()
            .find(|method| {
                method.item.name.raw().0 == name.as_bytes()
                    && method.item.descriptor.raw().0 == descriptor.as_bytes()
            })
            .unwrap_or_else(|| panic!("the probe declares {name}{descriptor}"));
        let analyzed = jarde_jvm::analyze_method_ir(
            std::slice::from_ref(&snapshot),
            &jarde_jvm::ir::MethodAnalysisRequest {
                environment: resolved.clone(),
                method: method.item.identity.clone(),
                stages: jarde_jvm::ir::AnalysisStage::ALL.to_vec(),
            },
            budget,
        )
        .unwrap();
        let scan = scan_array_helper_uses(analyzed.ir(), true, budget)
            .unwrap()
            .unwrap();
        assert!(scan.complete, "{name}{descriptor} scans completely");
        assert_eq!(scan.member.as_ref(), Some(&method.item.identity));
        scan
    };
    let calls = |scan: &ArrayHelperUseScan| {
        scan.direct_calls
            .iter()
            .map(|call| {
                (
                    call.bci,
                    call.opcode,
                    call.interface,
                    String::from_utf8_lossy(&call.target.owner.0).to_string(),
                    String::from_utf8_lossy(&call.target.name.0).to_string(),
                    String::from_utf8_lossy(&call.target.descriptor.0).to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let helper = method_reference(b"probe3/Owner", b"lambda$build$0", b"(II)I");

    // The helper's own single ordinary caller: one `invokestatic` at BCI 10, Methodref kind.
    let direct = scan_of("direct", "(II)I");
    assert_eq!(
        calls(&direct),
        vec![(
            10,
            0xb8,
            false,
            "probe3/Owner".to_owned(),
            "lambda$build$0".to_owned(),
            "(II)I".to_owned()
        )]
    );
    assert!(array_helper_has_direct_use(
        &helper,
        std::slice::from_ref(&direct)
    ));

    // A same-named overload is its own reference: the helper is not called here.
    let overload = scan_of("callOverload", "()I");
    assert_eq!(
        calls(&overload),
        vec![(
            6,
            0xb8,
            false,
            "probe3/Owner".to_owned(),
            "lambda$build$0".to_owned(),
            "(JJ)J".to_owned()
        )]
    );
    assert!(!array_helper_has_direct_use(
        &helper,
        std::slice::from_ref(&overload)
    ));

    // Another owner's same-named member is not the helper; the interface call keeps its kind.
    let other = scan_of("callOther", "()I");
    assert_eq!(
        calls(&other),
        vec![
            (
                5,
                0xb9,
                true,
                "java/util/List".to_owned(),
                "add".to_owned(),
                "(Ljava/lang/Object;)Z".to_owned()
            ),
            (
                13,
                0xb8,
                false,
                "probe3/Other".to_owned(),
                "lambda$build$0".to_owned(),
                "(II)I".to_owned()
            ),
        ]
    );
    assert!(!array_helper_has_direct_use(
        &helper,
        std::slice::from_ref(&other)
    ));

    // The lambda site is an `invokedynamic`, not an ordinary call: it stays a site tuple only.
    let build = scan_of("build", "(I)Lprobe3/Op;");
    assert!(build.direct_calls.is_empty());
    assert_eq!(build.invokedynamic_sites, vec![(1, 7, 0)]);
}
