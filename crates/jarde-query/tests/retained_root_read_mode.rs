//! Parity and ArchiveEntries savings tests for `EntryReadMode::RetainedRoot` vs `Direct`
//! across `scan_candidates_with_read_mode` and `execute_with_read_mode`.

use jarde_query::query::{
    ConsumerKind, ConsumerSchema, QueryRelation, QueryRequest, QueryTarget, execute_with_read_mode,
};
use jarde_query::xref::{CandidateFilter, EntryReadMode, scan_candidates_with_read_mode};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, Limits};
use jarde_reader::facts_cache::{FactsCache, FactsCapacity};
use jarde_reader::model::{ContainerId, ContainerOrigin, CoverageState, JvmBytes, SymbolRef};
use jarde_reader::view::{PhysicalScope, PhysicalView};

const OWNER_REFS: &[u8] = include_bytes!("fixtures/OwnerRefs.class");

fn limits(archive_entries: u64) -> Limits {
    Limits {
        input_bytes: 4 * 1024 * 1024,
        archive_entries,
        entry_bytes: 4 * 1024 * 1024,
        read_bytes: 4 * 1024 * 1024,
        class_bytes: 4 * 1024 * 1024,
        attribute_bytes: 4 * 1024 * 1024,
        code_bytes: 4 * 1024 * 1024,
        result_items: 100_000,
        output_bytes: 4 * 1024 * 1024,
        nested_depth: 8,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
        }
    }
    !crc
}

fn store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut count = 0u16;
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let offset = u32::try_from(out.len()).expect("offset fits u32");
        let crc = crc32(data);
        let len = u32::try_from(data.len()).expect("len fits u32");
        let name_len = u16::try_from(name_bytes.len()).expect("name len fits u16");

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
        count += 1;
    }
    let cd_offset = u32::try_from(out.len()).expect("cd offset fits u32");
    let cd_size = u32::try_from(central.len()).expect("cd size fits u32");
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn minimal_class(this_class: &[u8]) -> Vec<u8> {
    let object = b"java/lang/Object";
    let mut pool = Vec::new();
    pool.push(1_u8);
    pool.extend_from_slice(&u16::try_from(this_class.len()).unwrap().to_be_bytes());
    pool.extend_from_slice(this_class);
    pool.extend_from_slice(&[7, 0, 1]);
    pool.push(1_u8);
    pool.extend_from_slice(&u16::try_from(object.len()).unwrap().to_be_bytes());
    pool.extend_from_slice(object);
    pool.extend_from_slice(&[7, 0, 3]);

    let mut bytes = 0xcafebabe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&5_u16.to_be_bytes());
    bytes.extend_from_slice(&pool);
    bytes.extend_from_slice(&0x0021_u16.to_be_bytes());
    bytes.extend_from_slice(&2_u16.to_be_bytes());
    bytes.extend_from_slice(&4_u16.to_be_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0_u16.to_be_bytes());
    }
    bytes
}

fn multi_entry_jar() -> ArtifactSnapshot {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..12 {
        let internal = format!("p/Pad{i:02}");
        entries.push((
            format!("{internal}.class"),
            minimal_class(internal.as_bytes()),
        ));
    }
    entries.push((
        "META-INF/MANIFEST.MF".to_owned(),
        b"Manifest-Version: 1.0\nMain-Class: OwnerRefs\n".to_vec(),
    ));
    entries.push(("OwnerRefs.class".to_owned(), OWNER_REFS.to_vec()));
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);
    ArtifactSnapshot::open(ArtifactInput::bytes(jar), &mut Budget::new(limits(100_000)))
        .expect("jar opens")
}

fn consumers() -> ConsumerSchema {
    ConsumerSchema::new(
        1,
        [
            ConsumerKind::Invocation,
            ConsumerKind::Field,
            ConsumerKind::Type,
            ConsumerKind::Constant,
            ConsumerKind::Bootstrap,
            ConsumerKind::Resource,
        ],
    )
}

#[test]
fn retained_root_read_mode_matches_direct_parity_and_eliminates_root_archive_entries() {
    let snapshot = multi_entry_jar();
    let root = ContainerOrigin {
        snapshot: snapshot.id().clone(),
        root_container: ContainerId("root".into()),
        steps: Vec::new(),
    };
    let store = FactsCache::current(FactsCapacity::new(64, 1 << 22));
    let mut warm_setup = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let _ = snapshot
        .container_candidates(&root, b"OwnerRefs.class", &mut warm_setup)
        .expect("populate root facts");

    for scope in [
        PhysicalScope::SnapshotAll,
        PhysicalScope::ArtifactTree {
            root_container: ContainerId("root".into()),
        },
    ] {
        // 1. `scan_candidates_with_read_mode`
        let filter = CandidateFilter::Owner {
            owner: JvmBytes(b"OwnerRefs".to_vec()),
        };
        let mut direct_b = Budget::new(limits(100_000));
        let direct = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &consumers(),
            filter.clone(),
            0,
            EntryReadMode::Direct,
            &mut direct_b,
        )
        .expect("direct scan");

        let mut direct_warm_b = Budget::new(limits(100_000)).with_facts_cache(store.clone());
        let direct_warm = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &consumers(),
            filter.clone(),
            0,
            EntryReadMode::Direct,
            &mut direct_warm_b,
        )
        .expect("direct warm scan");

        let mut off_retained_b = Budget::new(limits(100_000));
        let off_retained = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &consumers(),
            filter.clone(),
            0,
            EntryReadMode::RetainedRoot,
            &mut off_retained_b,
        )
        .expect("off retained scan");

        let mut warm_retained_b = Budget::new(limits(0)).with_facts_cache(store.clone());
        let warm_retained = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &consumers(),
            filter,
            0,
            EntryReadMode::RetainedRoot,
            &mut warm_retained_b,
        )
        .expect("warm retained scan succeeds with 0 archive_entries");

        assert_eq!(
            direct.coverage.dimensions.artifact_structural.state,
            CoverageState::CompleteWithinSchema
        );
        assert!(!direct.items.is_empty());
        assert_eq!(warm_retained.items, direct.items);
        assert_eq!(warm_retained.coverage, direct.coverage);
        assert_eq!(warm_retained.diagnostics, direct.diagnostics);
        assert_eq!(warm_retained.has_more, direct.has_more);
        assert_eq!(off_retained.items, direct.items);
        assert_eq!(off_retained.coverage, direct.coverage);
        assert_eq!(off_retained.diagnostics, direct.diagnostics);
        assert_eq!(direct_warm.items, direct.items);

        assert_eq!(warm_retained_b.usage().archive_entries, 0);
        assert!(
            off_retained_b.usage().archive_entries > 0
                && off_retained_b.usage().archive_entries < direct_b.usage().archive_entries,
            "RetainedRoot materializes each class unit once across Code/Metadata/Bootstrap (off_retained={}, direct={})",
            off_retained_b.usage().archive_entries,
            direct_b.usage().archive_entries
        );
        assert_eq!(
            direct_warm_b.usage().archive_entries,
            direct_b.usage().archive_entries,
            "Direct mode must stay untouched even with a warm store"
        );
        assert!(direct_b.usage().archive_entries > 100);

        // 2. `execute_with_read_mode`
        let request = QueryRequest {
            relation: QueryRelation::MentionsSymbol,
            target: QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes(b"OwnerRefs".to_vec()),
                },
            },
            physical: PhysicalView {
                snapshot: snapshot.id().clone(),
                scope: scope.clone(),
            },
            consumers: consumers(),
            max_items: 0,
            cursor: None,
        };
        let mut q_direct_b = Budget::new(limits(100_000));
        let q_direct =
            execute_with_read_mode(&snapshot, &request, EntryReadMode::Direct, &mut q_direct_b)
                .expect("direct execute");

        let mut q_off_retained_b = Budget::new(limits(100_000));
        let q_off_retained = execute_with_read_mode(
            &snapshot,
            &request,
            EntryReadMode::RetainedRoot,
            &mut q_off_retained_b,
        )
        .expect("off retained execute");

        let mut q_warm_retained_b = Budget::new(limits(0)).with_facts_cache(store.clone());
        let q_warm_retained = execute_with_read_mode(
            &snapshot,
            &request,
            EntryReadMode::RetainedRoot,
            &mut q_warm_retained_b,
        )
        .expect("warm retained execute succeeds with 0 archive_entries");

        assert_eq!(q_warm_retained.items, q_direct.items);
        assert_eq!(q_warm_retained.coverage, q_direct.coverage);
        assert_eq!(q_warm_retained.diagnostics, q_direct.diagnostics);
        assert_eq!(q_warm_retained.page, q_direct.page);
        assert_eq!(q_off_retained.items, q_direct.items);
        assert_eq!(q_warm_retained_b.usage().archive_entries, 0);
        assert!(
            q_off_retained_b.usage().archive_entries > 0
                && q_off_retained_b.usage().archive_entries < q_direct_b.usage().archive_entries,
            "RetainedRoot materializes each class unit once across Code/Metadata/Bootstrap (off_retained={}, direct={})",
            q_off_retained_b.usage().archive_entries,
            q_direct_b.usage().archive_entries
        );
    }
}

#[test]
fn resource_consumer_prefilter_skips_unrelated_classes_but_never_skips_manifest_or_services() {
    use jarde_query::query::execute_with_read_mode_and_prefilter;
    use jarde_query::xref::scan_candidates_with_read_mode_and_prefilter;

    // Confirm single-owner `EntryReadMode` type identity across reader and query crates.
    let _: jarde_reader::artifact::EntryReadMode = EntryReadMode::RetainedRoot;
    let _: jarde_query::query::EntryReadMode = jarde_reader::artifact::EntryReadMode::Direct;

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..8 {
        let internal = format!("p/Unrelated{i:02}");
        entries.push((
            format!("{internal}.class"),
            minimal_class(internal.as_bytes()),
        ));
    }
    entries.push((
        "META-INF/MANIFEST.MF".to_owned(),
        b"Manifest-Version: 1.0\nMain-Class: p.TargetOwner\n".to_vec(),
    ));
    // Path deliberately ends with `.class` while also being a valid `META-INF/services/*`
    // resource registration so we verify `is_resource_candidate` guards it from prefiltering.
    entries.push((
        "META-INF/services/p.TargetOwner.class".to_owned(),
        b"p.TargetOwner\n".to_vec(),
    ));
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);
    let snapshot =
        ArtifactSnapshot::open(ArtifactInput::bytes(jar), &mut Budget::new(limits(100_000)))
            .expect("jar opens");

    let store = FactsCache::current(FactsCapacity::new(64, 1 << 22));
    let root = ContainerOrigin {
        snapshot: snapshot.id().clone(),
        root_container: ContainerId("root".into()),
        steps: Vec::new(),
    };
    let mut warm = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let _ = snapshot
        .container_candidates(&root, b"p/Unrelated00.class", &mut warm)
        .expect("warm root");

    let scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".into()),
    };
    let filter = CandidateFilter::Owner {
        owner: JvmBytes(b"p/TargetOwner".to_vec()),
    };

    // Baseline scan without prefilter reads all 8 unrelated `.class` entries + 2 resources.
    let mut base_b = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let base = scan_candidates_with_read_mode(
        &snapshot,
        &scope,
        &consumers(),
        filter.clone(),
        0,
        EntryReadMode::RetainedRoot,
        &mut base_b,
    )
    .expect("base scan");

    // Prefilter rejects EVERY `.class` location, proving:
    // 1. All 8 unrelated `.class` entries are skipped (`entry_bytes` strictly smaller), AND
    // 2. Both `META-INF/MANIFEST.MF` and `META-INF/services/p.TargetOwner.class` are STILL
    //    scanned and produce identical resource items!
    let mut prefilter_calls = 0usize;
    let mut filt_b = Budget::new(limits(0)).with_facts_cache(store.clone());
    let filt = scan_candidates_with_read_mode_and_prefilter(
        &snapshot,
        &scope,
        &consumers(),
        filter,
        0,
        EntryReadMode::RetainedRoot,
        &mut filt_b,
        &mut |_loc| {
            prefilter_calls += 1;
            false
        },
    )
    .expect("prefiltered scan");

    assert_eq!(
        prefilter_calls, 8,
        "only the 8 non-resource .class entries should consult prefilter"
    );
    assert_eq!(filt.items, base.items);
    assert_eq!(
        filt.items.len(),
        2,
        "expected both Manifest Main-Class and META-INF/services provider items: {:?}",
        filt.items
    );
    assert_eq!(filt_b.usage().archive_entries, 0);
    assert!(
        filt_b.usage().entry_bytes < base_b.usage().entry_bytes,
        "prefilter must avoid decompressing skipped .class entries (filt={}, base={})",
        filt_b.usage().entry_bytes,
        base_b.usage().entry_bytes
    );

    // Same check via `execute_with_read_mode_and_prefilter`.
    let request = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Class {
                owner: JvmBytes(b"p/TargetOwner".to_vec()),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope,
        },
        consumers: consumers(),
        max_items: 0,
        cursor: None,
    };
    let mut q_base_b = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let q_base = execute_with_read_mode(
        &snapshot,
        &request,
        EntryReadMode::RetainedRoot,
        &mut q_base_b,
    )
    .expect("base execute");

    let mut q_filt_b = Budget::new(limits(0)).with_facts_cache(store);
    let q_filt = execute_with_read_mode_and_prefilter(
        &snapshot,
        &request,
        EntryReadMode::RetainedRoot,
        &mut q_filt_b,
        &mut |_loc| false,
    )
    .expect("prefiltered execute");

    assert_eq!(q_filt.items, q_base.items);
    assert_eq!(q_filt.items.len(), 2);
    assert_eq!(q_filt_b.usage().archive_entries, 0);
    assert!(q_filt_b.usage().entry_bytes < q_base_b.usage().entry_bytes);
}

#[test]
fn retained_root_single_pass_unit_materialization_charges_once_and_respects_mid_unit_cancellation()
{
    use jarde_reader::budget::{BudgetDimension, CancellationToken};
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use jarde_reader::model::ExecutionReport;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let jar = store_zip(&[("OwnerRefs.class", OWNER_REFS)]);
    let snapshot =
        ArtifactSnapshot::open(ArtifactInput::bytes(jar), &mut Budget::new(limits(100_000)))
            .expect("single-class jar opens");
    let root = ContainerOrigin {
        snapshot: snapshot.id().clone(),
        root_container: ContainerId("root".into()),
        steps: Vec::new(),
    };
    let store = FactsCache::current(FactsCapacity::new(64, 1 << 22));
    let mut warm_setup = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let _ = snapshot
        .container_candidates(&root, b"OwnerRefs.class", &mut warm_setup)
        .expect("populate root facts");

    // Multi-consumer schema hitting Code (`Invocation`, `Type`), Metadata (`Type`, `Signature`),
    // and Bootstrap (`Type`, `Bootstrap`).
    let multi_consumers = ConsumerSchema::new(
        1,
        [
            ConsumerKind::Invocation,
            ConsumerKind::Type,
            ConsumerKind::Signature,
            ConsumerKind::Bootstrap,
        ],
    );
    let filter = CandidateFilter::Owner {
        owner: JvmBytes(b"OwnerRefs".to_vec()),
    };
    let class_len = u64::try_from(OWNER_REFS.len()).expect("class length fits u64");

    // 1. `Direct` reads the hit class 3x (independently for Code, Metadata, Bootstrap).
    let mut direct_b = Budget::new(limits(100_000));
    let direct = scan_candidates_with_read_mode(
        &snapshot,
        &PhysicalScope::SnapshotAll,
        &multi_consumers,
        filter.clone(),
        0,
        EntryReadMode::Direct,
        &mut direct_b,
    )
    .expect("direct multi-consumer scan");
    assert!(!direct.items.is_empty());
    assert_eq!(
        direct_b.usage().entry_bytes,
        class_len * 3,
        "Direct mode must preserve independent Code/Metadata/Bootstrap reads"
    );
    assert_eq!(direct_b.usage().read_bytes, class_len * 3);

    // 2. `RetainedRoot` (both cache-OFF and warm cache-ON) materializes the hit class ONCE.
    for use_cache in [false, true] {
        let mut retained_b = Budget::new(limits(100_000));
        if use_cache {
            retained_b = retained_b.with_facts_cache(store.clone());
        }
        let retained = scan_candidates_with_read_mode(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &multi_consumers,
            filter.clone(),
            0,
            EntryReadMode::RetainedRoot,
            &mut retained_b,
        )
        .expect("retained multi-consumer scan");

        assert_eq!(retained.items, direct.items);
        assert_eq!(retained.coverage, direct.coverage);
        assert_eq!(retained.diagnostics, direct.diagnostics);
        assert_eq!(
            retained_b.usage().entry_bytes,
            class_len,
            "RetainedRoot must charge entry_bytes ONCE (use_cache={use_cache})"
        );
        assert_eq!(
            retained_b.usage().read_bytes,
            class_len,
            "RetainedRoot must charge read_bytes ONCE (use_cache={use_cache})"
        );
    }

    // 3. Mid-unit cancellation: cancel deterministically after Code finishes publishing its
    //    items (while Metadata and Bootstrap are next on the same unit and will hit the
    //    `OnceCell`s). Both `Direct` and `RetainedRoot` must stop with `Cancelled` before
    //    Metadata publishes any item.
    let code_only = ConsumerSchema::new(1, [ConsumerKind::Invocation]);
    let mut code_only_b = Budget::new(limits(100_000));
    let code_scan = scan_candidates_with_read_mode(
        &snapshot,
        &PhysicalScope::SnapshotAll,
        &code_only,
        filter.clone(),
        0,
        EntryReadMode::RetainedRoot,
        &mut code_only_b,
    )
    .expect("code-only scan");
    assert!(
        direct.items.len() > code_scan.items.len(),
        "fixture must emit additional Metadata/Bootstrap items beyond Code (all={}, code={})",
        direct.items.len(),
        code_scan.items.len()
    );

    #[derive(Debug)]
    struct CancelOnCharge {
        target: usize,
        charges: AtomicUsize,
        token: CancellationToken,
    }
    impl LedgerObserver for CancelOnCharge {
        fn entry(&self, site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
            if matches!(site, LedgerSite::Charge(_)) {
                let seen = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if seen == self.target {
                    self.token.cancel();
                }
            }
        }
        fn refusal(&self, _site: LedgerSite, _dimension: Option<BudgetDimension>) {}
    }

    // First count exact `Charge` events through Code-only under `RetainedRoot` on warm store.
    let count_obs = Arc::new(CancelOnCharge {
        target: usize::MAX,
        charges: AtomicUsize::new(0),
        token: CancellationToken::new(),
    });
    let mut probe_b = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let probe_ledger = OperationLedger::new(&probe_b).with_observer(count_obs.clone());
    probe_b.with_ledger(probe_ledger, UsageOwner::Methods);
    let _ = scan_candidates_with_read_mode(
        &snapshot,
        &PhysicalScope::SnapshotAll,
        &code_only,
        filter.clone(),
        0,
        EntryReadMode::RetainedRoot,
        &mut probe_b,
    )
    .expect("probe code-only scan");
    let cancel_after_code = count_obs.charges.load(Ordering::SeqCst);
    assert!(cancel_after_code > 0);

    // Now run the full multi-consumer scan cancelling right as Code finishes, so Metadata hits
    // the populated `OnceCell` and MUST observe `ctx.budget().poll()?` -> `Cancelled`.
    let token = CancellationToken::new();
    let obs = Arc::new(CancelOnCharge {
        target: cancel_after_code,
        charges: AtomicUsize::new(0),
        token: token.clone(),
    });
    let mut cancel_b =
        Budget::with_cancellation_token(limits(100_000), token).with_facts_cache(store);
    let ledger = OperationLedger::new(&cancel_b).with_observer(obs);
    cancel_b.with_ledger(ledger, UsageOwner::Methods);
    let cancelled = scan_candidates_with_read_mode(
        &snapshot,
        &PhysicalScope::SnapshotAll,
        &multi_consumers,
        filter,
        0,
        EntryReadMode::RetainedRoot,
        &mut cancel_b,
    )
    .expect("cancelled scan returns partial/cancelled report");
    assert!(
        matches!(cancelled.execution, ExecutionReport::Cancelled { .. }),
        "expected Cancelled execution when token cancels before Metadata `OnceCell` hit, got {:?}",
        cancelled.execution
    );
    assert!(
        cancelled.items.len() < direct.items.len(),
        "mid-unit cancellation must stop before publishing Metadata/Bootstrap items (got {}, full={})",
        cancelled.items.len(),
        direct.items.len()
    );
}

#[test]
fn nested_war_artifact_tree_query_reuses_retained_nested_jars_for_scope_and_entry_cursors() {
    use jarde_query::xref::scan_candidates_with_read_mode_and_prefilter;

    // Build a WAR with:
    // - WEB-INF/lib/dep-a.jar -> OwnerRefs.class + nested/deep.jar -> OwnerRefs.class
    // - WEB-INF/lib/dep-b.jar -> OwnerRefs.class
    let deep_jar = store_zip(&[("OwnerRefs.class", OWNER_REFS)]);
    let dep_a_jar = store_zip(&[
        ("OwnerRefs.class", OWNER_REFS),
        ("nested/deep.jar", &deep_jar),
    ]);
    let dep_b_jar = store_zip(&[("OwnerRefs.class", OWNER_REFS)]);
    let war = store_zip(&[
        ("WEB-INF/lib/dep-a.jar", &dep_a_jar),
        ("WEB-INF/lib/dep-b.jar", &dep_b_jar),
    ]);
    let snapshot =
        ArtifactSnapshot::open(ArtifactInput::bytes(war), &mut Budget::new(limits(100_000)))
            .expect("war opens");
    let scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".into()),
    };

    // Warm the retained store with root + all nested jars.
    let store = FactsCache::current(FactsCapacity::new(32, 1 << 22));
    let mut warm_setup_b = Budget::new(limits(100_000)).with_facts_cache(store.clone());
    let mut warm_cursor = snapshot
        .entry_cursor_retained_root(&scope)
        .expect("entry cursor");
    while warm_cursor
        .next_entry(&mut warm_setup_b)
        .expect("warm walk")
        .is_some()
    {}
    assert_eq!(store.report().containers, 4);

    // Test BOTH non-resource (exercises `UnitStream::Walked` -> `scope_cursor_retained_root`)
    // AND resource-enabled (exercises `UnitStream::Entries` -> `entry_cursor_retained_root`).
    let non_resource_consumers = ConsumerSchema::new(
        1,
        [
            ConsumerKind::Invocation,
            ConsumerKind::Type,
            ConsumerKind::Bootstrap,
        ],
    );
    let filter = CandidateFilter::Owner {
        owner: JvmBytes(b"OwnerRefs".to_vec()),
    };
    let owner_len = u64::try_from(OWNER_REFS.len()).expect("class length fits u64");

    for (label, schema) in [
        ("scope_cursor (non-resource)", non_resource_consumers),
        ("entry_cursor (with resource)", consumers()),
    ] {
        // 1. Direct vs warm RetainedRoot parity + zero nested-jar container charges.
        let mut direct_b = Budget::new(limits(100_000));
        let direct = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &schema,
            filter.clone(),
            0,
            EntryReadMode::Direct,
            &mut direct_b,
        )
        .expect("direct WAR scan");
        assert_eq!(
            direct.coverage.dimensions.artifact_structural.state,
            CoverageState::CompleteWithinSchema
        );
        assert!(!direct.items.is_empty());

        let mut warm_b = Budget::new(limits(0)).with_facts_cache(store.clone());
        let warm = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &schema,
            filter.clone(),
            0,
            EntryReadMode::RetainedRoot,
            &mut warm_b,
        )
        .expect("warm WAR scan succeeds with 0 archive_entries");
        assert_eq!(warm.items, direct.items, "{label}: items parity");
        assert_eq!(warm.coverage, direct.coverage, "{label}: coverage parity");
        assert_eq!(
            warm.diagnostics, direct.diagnostics,
            "{label}: diagnostics parity"
        );
        assert_eq!(
            warm_b.usage().archive_entries,
            0,
            "{label}: 0 archive_entries"
        );
        // Only the 3 `OwnerRefs.class` payloads (1x each) are read; ZERO bytes charged for
        // re-materializing `dep-a.jar`, `deep.jar`, or `dep-b.jar`!
        assert_eq!(
            warm_b.usage().entry_bytes,
            owner_len * 3,
            "{label}: only the 3 class entries should charge entry_bytes on warm nested jars"
        );

        // When prefilter rejects every `.class`, warm RetainedRoot charges ZERO entry_bytes and
        // ZERO archive_entries across the entire nested WAR!
        let mut skipped_b = Budget::new(Limits {
            archive_entries: 0,
            entry_bytes: 0,
            read_bytes: 0,
            ..limits(100_000)
        })
        .with_facts_cache(store.clone());
        let skipped = scan_candidates_with_read_mode_and_prefilter(
            &snapshot,
            &scope,
            &schema,
            filter.clone(),
            0,
            EntryReadMode::RetainedRoot,
            &mut skipped_b,
            &mut |_| false,
        )
        .expect("warm prefiltered WAR scan charges 0 entry_bytes");
        assert!(skipped.items.is_empty());
        assert_eq!(skipped_b.usage().entry_bytes, 0);
        assert_eq!(skipped_b.usage().archive_entries, 0);

        // 2. Tighter `NestedDepth = 1` on warm hit degrades depth-2 `deep.jar` cleanly and
        //    still scans sibling `dep-b.jar`, matching `Direct`.
        let depth1 = Limits {
            nested_depth: 1,
            ..limits(100_000)
        };
        let mut d1_direct_b = Budget::new(depth1.clone());
        let d1_direct = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &schema,
            filter.clone(),
            0,
            EntryReadMode::Direct,
            &mut d1_direct_b,
        )
        .expect("direct depth-1 scan");
        let mut d1_warm_b = Budget::new(Limits {
            archive_entries: 0,
            ..depth1
        })
        .with_facts_cache(store.clone());
        let d1_warm = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &schema,
            filter.clone(),
            0,
            EntryReadMode::RetainedRoot,
            &mut d1_warm_b,
        )
        .expect("warm depth-1 scan");
        assert_eq!(
            d1_warm.items, d1_direct.items,
            "{label}: depth-1 items parity"
        );
        assert_eq!(
            d1_warm.coverage, d1_direct.coverage,
            "{label}: depth-1 coverage parity"
        );
        assert_eq!(
            d1_warm.diagnostics, d1_direct.diagnostics,
            "{label}: depth-1 diagnostics parity"
        );
        assert!(
            d1_warm
                .diagnostics
                .iter()
                .any(|d| d.code.contains("nested_depth")),
            "{label}: expected nested_depth subtree diagnostic, got {:?}",
            d1_warm.diagnostics
        );
        if schema.kinds.contains(&ConsumerKind::Resource) {
            assert_eq!(
                d1_warm.coverage.dimensions.artifact_structural.state,
                CoverageState::Partial
            );
        }
        assert!(
            d1_warm.items.len() < direct.items.len() && !d1_warm.items.is_empty(),
            "{label}: depth-1 scan must skip depth-2 deep.jar while still finding dep-a and dep-b"
        );

        // 3. Cache-OFF parity with Direct.
        let mut off_b = Budget::new(limits(100_000));
        let off = scan_candidates_with_read_mode(
            &snapshot,
            &scope,
            &schema,
            filter.clone(),
            0,
            EntryReadMode::RetainedRoot,
            &mut off_b,
        )
        .expect("cache-off RetainedRoot WAR scan");
        assert_eq!(off.items, direct.items, "{label}: cache-off items parity");
        assert_eq!(
            off.coverage, direct.coverage,
            "{label}: cache-off coverage parity"
        );
        assert_eq!(
            off.diagnostics, direct.diagnostics,
            "{label}: cache-off diagnostics parity"
        );
    }
}
