use super::*;

fn id(name: &[u8]) -> PhysicalMethodId {
    PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: jarde_reader::model::PhysicalClassLocation::StandaloneRoot {
                snapshot: jarde_reader::model::SnapshotId("lambda-census".to_owned()),
            },
            class_bytes: jarde_reader::model::ClassBytesId {
                digest: jarde_reader::model::Digest("00".repeat(32)),
                length: 1,
            },
            variant: jarde_reader::model::PhysicalVariant::Base,
        },
        name: jarde_reader::model::JvmBytes(name.to_vec()),
        descriptor: jarde_reader::model::JvmBytes(b"()Ljava/util/function/IntSupplier;".to_vec()),
    }
}

fn target() -> RawMethodReference {
    RawMethodReference {
        owner: jarde_reader::model::JvmBytes(b"p/S".to_vec()),
        name: jarde_reader::model::JvmBytes(b"lambda$x$0".to_vec()),
        descriptor: jarde_reader::model::JvmBytes(b"()I".to_vec()),
    }
}

fn candidate(member: PhysicalMethodId) -> LambdaHelperUseSite {
    LambdaHelperUseSite {
        member,
        helper: target(),
        bootstrap_index: 0,
        implementation_index: 21,
        use_site: 4,
        site_cp: 17,
    }
}

fn method_handle(cp_index: u16) -> ArrayBootstrapArgument {
    ArrayBootstrapArgument::MethodHandle {
        cp_index,
        target: target(),
    }
}

fn scan(
    member: PhysicalMethodId,
    rows: Vec<ArrayBootstrapRow>,
    sites: Vec<(u32, u16, u16)>,
) -> ArrayHelperUseScan {
    ArrayHelperUseScan {
        complete: true,
        member: Some(member),
        direct_calls: Vec::new(),
        ldc_handles: Vec::new(),
        bootstrap_rows: rows,
        invokedynamic_sites: sites,
        dynamic_bootstrap_indices: Vec::new(),
    }
}

fn row(index: u16, arguments: Vec<ArrayBootstrapArgument>) -> ArrayBootstrapRow {
    ArrayBootstrapRow {
        index,
        bootstrap: None,
        arguments,
    }
}

fn budget() -> Budget {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.ir_items = u64::MAX;
    limits.elapsed_millis = u64::MAX;
    Budget::new(limits)
}

#[test]
fn shared_bootstrap_row_rejects_any_unprojected_invokedynamic_site() {
    let member = id(b"make");
    let candidate = candidate(member.clone());
    let rows = vec![row(
        0,
        vec![ArrayBootstrapArgument::Other, method_handle(21)],
    )];
    let scans = vec![scan(member.clone(), rows, vec![(4, 17, 0), (9, 18, 0)])];
    assert!(
        lambda_helper_census_refusal(&[candidate], &scans, &mut budget())
            .unwrap()
            .unwrap()
            .contains("unprojected invokedynamic")
    );
}

#[test]
fn nested_dynamic_bootstrap_with_helper_in_non_implementation_argument_is_rejected() {
    let member = id(b"make");
    let candidate = candidate(member.clone());
    let rows = vec![
        row(
            0,
            vec![
                ArrayBootstrapArgument::Other,
                method_handle(21),
                ArrayBootstrapArgument::Dynamic { bootstrap_index: 1 },
            ],
        ),
        row(1, vec![method_handle(21)]),
    ];
    let scans = vec![scan(member, rows, vec![(4, 17, 0)])];
    assert!(
        lambda_helper_census_refusal(&[candidate], &scans, &mut budget())
            .unwrap()
            .is_some()
    );
}

#[test]
fn direct_helper_invocation_and_incomplete_scan_both_refuse() {
    let member = id(b"make");
    let candidate = candidate(member.clone());
    let rows = vec![row(
        0,
        vec![ArrayBootstrapArgument::Other, method_handle(21)],
    )];
    let mut direct_scan = scan(member.clone(), rows.clone(), vec![(4, 17, 0)]);
    direct_scan.direct_calls.push(target());
    assert!(
        lambda_helper_census_refusal(
            std::slice::from_ref(&candidate),
            std::slice::from_ref(&direct_scan),
            &mut budget()
        )
        .unwrap()
        .unwrap()
        .contains("direct invocation")
    );

    let mut incomplete = scan(member, rows, vec![(4, 17, 0)]);
    incomplete.direct_calls.clear();
    incomplete.complete = false;
    assert!(
        lambda_helper_census_refusal(&[candidate], &[incomplete], &mut budget())
            .unwrap()
            .unwrap()
            .contains("incomplete")
    );
}

#[test]
fn constant_dynamic_reuse_of_an_owned_lambda_row_refuses_projection() {
    let member = id(b"make");
    let candidate = candidate(member.clone());
    let rows = vec![row(
        0,
        vec![ArrayBootstrapArgument::Other, method_handle(21)],
    )];
    let mut scan = scan(member, rows, vec![(4, 17, 0)]);
    scan.dynamic_bootstrap_indices.push(0);
    assert!(
        lambda_helper_census_refusal(&[candidate], &[scan], &mut budget())
            .unwrap()
            .unwrap()
            .contains("CONSTANT_Dynamic")
    );
}

#[test]
fn nested_dynamic_back_edge_to_earlier_owned_row_refuses_independent_of_queue_order() {
    let member = id(b"make");
    let candidate = candidate(member.clone());
    let rows = vec![
        row(0, vec![ArrayBootstrapArgument::Other, method_handle(21)]),
        row(
            1,
            vec![ArrayBootstrapArgument::Dynamic { bootstrap_index: 0 }],
        ),
    ];
    let mut scan = scan(member, rows, vec![(4, 17, 0)]);
    // Seed row 1 after the owned row 0 in queue order. Its nested Dynamic edge still makes
    // row 0 ConstantDynamic-reachable, so validation must happen after closure discovery.
    scan.dynamic_bootstrap_indices.push(1);
    assert!(
        lambda_helper_census_refusal(&[candidate], &[scan], &mut budget())
            .unwrap()
            .unwrap()
            .contains("CONSTANT_Dynamic")
    );
}

#[test]
fn cancellation_stops_class_census_before_publication() {
    let member = id(b"make");
    let candidate = candidate(member.clone());
    let rows = vec![row(
        0,
        vec![ArrayBootstrapArgument::Other, method_handle(21)],
    )];
    let scans = vec![scan(member, rows, vec![(4, 17, 0)])];
    let mut budget = budget();
    budget.cancellation_token().cancel();
    assert!(matches!(
        lambda_helper_census_refusal(&[candidate], &scans, &mut budget),
        Err(Error::Cancelled { .. })
    ));
}
