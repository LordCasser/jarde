//! Targeted tests for `ContainerFactsHandle`, `enumerate_with_handle`,
//! `enumerate_artifact_tree_with_root_handle`, `EntryCursor`, and `ScopeCursor` linear entry reads.

use std::io::{Cursor, Write};

use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot, PhysicalEntry};
use jarde_reader::budget::{Budget, BudgetDimension, CancellationToken, Limits};
use jarde_reader::error::Error;
use jarde_reader::facts_cache::{FactsCache, FactsCapacity};
use jarde_reader::model::{
    ArchiveNameBytes, ContainerId, ContainerOriginStep, ExecutionReport, PhysicalClassLocation,
};
use jarde_reader::view::PhysicalScope;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};

const STORED: u16 = 0;
const DEFLATED: u16 = 8;

fn limits() -> Limits {
    Limits {
        input_bytes: 1 << 22,
        archive_entries: 100_000,
        entry_bytes: 1 << 22,
        read_bytes: 1 << 22,
        class_bytes: 1 << 22,
        attribute_bytes: 1 << 22,
        code_bytes: 1 << 22,
        result_items: 100_000,
        output_bytes: 1 << 22,
        nested_depth: 8,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    }
}

fn budget() -> Budget {
    Budget::new(limits())
}

fn zip(entries: &[(&[u8], &[u8], u16)]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data, method) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(*method))
                .start()
                .expect("start entry");
            if *method == DEFLATED {
                let encoder =
                    flate2::write::DeflateEncoder::new(&mut entry, flate2::Compression::default());
                let mut writer = config.wrap(encoder);
                writer.write_all(data).expect("write deflated payload");
                let (encoder, descriptor) = writer.finish().expect("finish writer");
                encoder.finish().expect("finish deflate");
                entry.finish(descriptor).expect("finish entry");
            } else {
                let mut writer = config.wrap(&mut entry);
                writer.write_all(data).expect("write stored payload");
                let (_, descriptor) = writer.finish().expect("finish writer");
                entry.finish(descriptor).expect("finish entry");
            }
        }
        archive.finish().expect("finish archive");
    }
    output.into_inner()
}

fn minimal_class() -> Vec<u8> {
    let mut bytes = 0xcafe_babe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&5_u16.to_be_bytes());
    bytes.push(1);
    bytes.extend_from_slice(&6_u16.to_be_bytes());
    bytes.extend_from_slice(b"p/Seed");
    bytes.push(7);
    bytes.extend_from_slice(&1_u16.to_be_bytes());
    bytes.push(1);
    bytes.extend_from_slice(&16_u16.to_be_bytes());
    bytes.extend_from_slice(b"java/lang/Object");
    bytes.push(7);
    bytes.extend_from_slice(&3_u16.to_be_bytes());
    bytes.extend_from_slice(&0x0021_u16.to_be_bytes());
    bytes.extend_from_slice(&2_u16.to_be_bytes());
    bytes.extend_from_slice(&4_u16.to_be_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0_u16.to_be_bytes());
    }
    bytes
}

fn open(bytes: Vec<u8>) -> ArtifactSnapshot {
    ArtifactSnapshot::open(ArtifactInput::bytes(bytes), &mut budget()).expect("open snapshot")
}

fn tree_scope() -> PhysicalScope {
    PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".into()),
    }
}

fn nested_tree_snapshot() -> ArtifactSnapshot {
    let cls = minimal_class();
    let deepest = zip(&[(b"p/Deep.class", &cls, STORED)]);
    let inner = zip(&[
        (b"p/Inner.class", &cls, DEFLATED),
        (b"lib/deep.jar", &deepest, STORED),
        (b"notes.txt", b"nested-note", STORED),
    ]);
    let root = zip(&[
        (
            b"META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\r\n",
            STORED,
        ),
        (b"p/Root.class", &cls, DEFLATED),
        (b"lib/inner.jar", &inner, DEFLATED),
        (b"plain.txt", b"root-note", STORED),
    ]);
    open(root)
}

#[test]
fn entry_cursor_root_handle_survives_exhaustion_and_reads_without_rescan() {
    let snapshot = nested_tree_snapshot();
    let mut cursor = snapshot
        .entry_cursor(&tree_scope())
        .expect("open entry cursor");
    assert!(cursor.container_facts().is_none());
    assert!(cursor.root_container_facts().is_none());

    let mut walk_budget = budget();
    let mut all_entries: Vec<PhysicalEntry> = Vec::new();
    while let Some(item) = cursor.next_entry(&mut walk_budget).expect("walk entry") {
        let current = cursor
            .container_facts()
            .expect("active container handle while walking");
        assert_eq!(current.origin(), &item.entry.id.origin);

        // Reading current entry through cursor charges zero `archive_entries`.
        let mut read_budget = Budget::new(Limits {
            archive_entries: 0,
            ..limits()
        });
        let via_cursor = cursor
            .read_current_entry_for_analysis(&item.entry, &mut read_budget)
            .expect("read current entry");
        assert_eq!(read_budget.usage().archive_entries, 0);
        assert_eq!(via_cursor.entry, item.entry.id);

        let mut direct_budget = budget();
        let via_direct = snapshot
            .read_entry_for_analysis(&item.entry, &mut direct_budget)
            .expect("direct read");
        assert_eq!(via_cursor.bytes, via_direct.bytes);
        assert_eq!(via_cursor.content_digest, via_direct.content_digest);
        all_entries.push(item.entry);
    }

    // After exhaustion, stack is drained (`container_facts() == None`), while
    // `root_container_facts()` remains available for Phase 2 reads.
    assert!(cursor.container_facts().is_none());
    let root_handle = cursor
        .root_container_facts()
        .expect("root handle survives exhaustion");
    assert!(root_handle.origin().steps.is_empty());

    let root_entry = all_entries
        .iter()
        .find(|entry| entry.id.raw_name.0 == b"p/Root.class")
        .expect("root class entry");
    let mut post_budget = Budget::new(Limits {
        archive_entries: 0,
        ..limits()
    });
    let materialized = root_handle
        .read_entry_for_analysis(root_entry, &mut post_budget)
        .expect("root handle reads after exhaustion");
    assert_eq!(post_budget.usage().archive_entries, 0);
    assert_eq!(materialized.bytes, minimal_class());

    // After exhaustion, `read_current_entry_for_analysis` rejects same-snapshot entries with
    // `entry_origin_mismatch` because no container is currently open.
    assert!(matches!(
        cursor.read_current_entry_for_analysis(root_entry, &mut budget()),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
    ));

    // EntryCursor must never populate `held_facts`, so a subsequent `read_retained_entry_for_analysis`
    // without FactsCache still scans linearly.
    let mut no_cache = budget();
    let _ = snapshot
        .read_retained_entry_for_analysis(root_entry, &mut no_cache)
        .expect("retained read without cache");
    assert_eq!(no_cache.usage().archive_entries, root_entry.id.ordinal + 1);
}

#[test]
fn scope_cursor_read_current_entry_for_analysis_reads_linearly_and_enforces_isolation() {
    let snapshot = nested_tree_snapshot();
    let other = open(zip(&[(b"p/Other.class", &minimal_class(), STORED)]));
    let other_entry = other
        .enumerate(&mut budget())
        .expect("enumerate other")
        .entries
        .remove(0);

    let mut cursor = snapshot
        .scope_cursor(&tree_scope())
        .expect("open scope cursor");
    let mut walk_budget = budget();
    let mut first_root_entry: Option<PhysicalEntry> = None;
    let mut saw_nested = false;

    while let Some(class) = cursor.next_class(&mut walk_budget).expect("next class") {
        let PhysicalClassLocation::ArchiveEntry { entry: id } = class.location else {
            panic!("expected archive entry");
        };
        let record = snapshot
            .container_record(&id, &mut walk_budget)
            .expect("container record")
            .expect("record exists");

        // Foreign snapshot entry rejected with `entry_snapshot_mismatch`.
        assert!(matches!(
            cursor.read_current_entry_for_analysis(&other_entry, &mut budget()),
            Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
        ));

        let mut read_budget = Budget::new(Limits {
            archive_entries: 0,
            ..limits()
        });
        let materialized = cursor
            .read_current_entry_for_analysis(&record, &mut read_budget)
            .expect("read current class");
        assert_eq!(read_budget.usage().archive_entries, 0);
        assert_eq!(materialized.bytes, minimal_class());

        if record.id.origin.steps.is_empty() {
            first_root_entry = Some(record);
        } else {
            saw_nested = true;
            if let Some(root_entry) = first_root_entry.as_ref() {
                // While cursor is inside nested container, root entry is rejected as wrong origin.
                assert!(matches!(
                    cursor.read_current_entry_for_analysis(root_entry, &mut budget()),
                    Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
                ));
            }
        }
    }
    assert!(saw_nested);
}

#[test]
fn container_facts_handle_read_entry_enforces_strict_check_order_and_rejects_forgeries() {
    let snap_a = nested_tree_snapshot();
    let snap_b = open(zip(&[(b"p/Other.class", &minimal_class(), STORED)]));

    let (tree_a, handle_a) = snap_a
        .enumerate_artifact_tree_with_root_handle(&mut budget())
        .expect("enumerate tree");
    let root_handle_a = handle_a.expect("complete root handle");
    let root_entry_a = &tree_a.containers[0].entries[1]; // p/Root.class
    let nested_entry_a = &tree_a.containers[1].entries[0]; // p/Inner.class inside lib/inner.jar
    let entry_b = snap_b
        .enumerate(&mut budget())
        .expect("enumerate b")
        .entries
        .remove(0);

    // 1. Cross-snapshot mismatch runs BEFORE cancellation (`budget.poll()`).
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let mut cancelled_b = Budget::with_cancellation_token(limits(), cancelled.clone());
    assert!(matches!(
        root_handle_a.read_entry_for_analysis(&entry_b, &mut cancelled_b),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));

    // 2. Origin mismatch runs BEFORE cancellation (`budget.poll()`).
    assert!(matches!(
        root_handle_a.read_entry_for_analysis(nested_entry_a, &mut cancelled_b),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
    ));

    // 3. Cancellation runs BEFORE forged-entry checks (`entry_not_found` / `entry_locator_mismatch`).
    let mut forged_absent = root_entry_a.clone();
    forged_absent.id.ordinal = 999;
    assert!(matches!(
        root_handle_a.read_entry_for_analysis(&forged_absent, &mut cancelled_b),
        Err(Error::Cancelled { .. })
    ));

    // 4. Forged entries rejected with exact error codes on active budget.
    assert!(matches!(
        root_handle_a.read_entry_for_analysis(&forged_absent, &mut budget()),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_not_found"
    ));

    let mut forged_name = root_entry_a.clone();
    forged_name.id.raw_name = ArchiveNameBytes(b"p/Fake.class".to_vec());
    assert!(matches!(
        root_handle_a.read_entry_for_analysis(&forged_name, &mut budget()),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_locator_mismatch"
    ));

    let mut forged_meta = root_entry_a.clone();
    forged_meta.uncompressed_size = 0;
    assert!(matches!(
        root_handle_a.read_entry_for_analysis(&forged_meta, &mut budget()),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_metadata_mismatch"
    ));
}

#[test]
fn open_child_container_facts_validates_all_six_preconditions_before_facts_cache() {
    let snapshot = nested_tree_snapshot();
    let (tree, root_handle) = snapshot
        .enumerate_artifact_tree_with_root_handle(&mut budget())
        .expect("enumerate tree");
    let root_handle = root_handle.expect("root handle");

    let inner_origin = &tree.containers[1].origin;
    let valid_step = inner_origin.steps[0].clone();
    assert_eq!(valid_step.via_raw_name.0, b"lib/inner.jar");

    // Pre-warm FactsCache with the valid child container so we can prove failed preconditions
    // NEVER consult FactsCache.
    let cache = FactsCache::current(FactsCapacity::new(16, 1 << 22));
    let mut warm_b = budget().with_facts_cache(cache.clone());
    let warmed_child = root_handle
        .open_child_container_facts(&valid_step, &mut warm_b)
        .expect("warm child container");
    assert_eq!(warmed_child.origin(), inner_origin);
    assert_eq!(cache.report().containers, 1);

    let consultations_before = cache.report().container_consultations;

    // Precondition 1: budget.poll()? (Cancellation beats everything, including bad child_container)
    let token = CancellationToken::new();
    token.cancel();
    let mut bad_child_step = valid_step.clone();
    bad_child_step.child_container = ContainerId("forged-child".into());
    let mut b1 = Budget::with_cancellation_token(limits(), token).with_facts_cache(cache.clone());
    assert!(matches!(
        root_handle.open_child_container_facts(&bad_child_step, &mut b1),
        Err(Error::Cancelled { .. })
    ));
    assert_eq!(cache.report().container_consultations, consultations_before);

    // Precondition 2: derive_child_container check runs BEFORE nested_depth=0 check and FactsCache.
    let mut b2 = Budget::new(Limits {
        nested_depth: 0,
        ..limits()
    })
    .with_facts_cache(cache.clone());
    assert!(matches!(
        root_handle.open_child_container_facts(&bad_child_step, &mut b2),
        Err(Error::InvalidInput { ref code, .. }) if code == "child_container_mismatch"
    ));
    assert_eq!(cache.report().container_consultations, consultations_before);

    // Precondition 3: budget.check_nested_depth(depth)? runs BEFORE FactsCache even when warm!
    let mut b3 = Budget::new(Limits {
        nested_depth: 0,
        ..limits()
    })
    .with_facts_cache(cache.clone());
    assert!(matches!(
        root_handle.open_child_container_facts(&valid_step, &mut b3),
        Err(Error::BudgetExceeded {
            dimension: BudgetDimension::NestedDepth,
            ..
        })
    ));
    assert_eq!(cache.report().container_consultations, consultations_before);

    // Helper to build a step with genuine derived `child_container` for forged parent lookups.
    let derive_step = |via_ordinal: u64, via_raw_name: &[u8]| -> ContainerOriginStep {
        let mut hasher = blake3::Hasher::new();
        let hash_lp = |h: &mut blake3::Hasher, bytes: &[u8]| {
            h.update(&(bytes.len() as u64).to_le_bytes());
            h.update(bytes);
        };
        hasher.update(b"jarde.child-container.v1\0");
        hash_lp(&mut hasher, root_handle.origin().snapshot.0.as_bytes());
        hash_lp(
            &mut hasher,
            root_handle.origin().root_container.0.as_bytes(),
        );
        hasher.update(&(root_handle.origin().steps.len() as u64).to_le_bytes());
        hasher.update(&via_ordinal.to_le_bytes());
        hash_lp(&mut hasher, via_raw_name);
        ContainerOriginStep {
            via_ordinal,
            via_raw_name: ArchiveNameBytes(via_raw_name.to_vec()),
            child_container: ContainerId(hasher.finalize().to_hex().to_string()),
        }
    };

    // Precondition 4: self.facts.record(position) -> `entry_not_found`
    let missing_step = derive_step(99, b"lib/missing.jar");
    let mut b4 = budget().with_facts_cache(cache.clone());
    assert!(matches!(
        root_handle.open_child_container_facts(&missing_step, &mut b4),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_not_found"
    ));
    assert_eq!(cache.report().container_consultations, consultations_before);

    // Precondition 5: parent_entry.id.raw_name.0 == step.via_raw_name.0 -> `entry_locator_mismatch`
    let wrong_name_step = derive_step(valid_step.via_ordinal, b"lib/other.jar");
    let mut b5 = budget().with_facts_cache(cache.clone());
    assert!(matches!(
        root_handle.open_child_container_facts(&wrong_name_step, &mut b5),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_locator_mismatch"
    ));
    assert_eq!(cache.report().container_consultations, consultations_before);

    // Precondition 6: parent_entry.nested_archive == CandidateNotScanned -> `nested_parent_not_candidate`
    let non_candidate_step = derive_step(1, b"p/Root.class");
    let mut b6 = budget().with_facts_cache(cache.clone());
    assert!(matches!(
        root_handle.open_child_container_facts(&non_candidate_step, &mut b6),
        Err(Error::InvalidInput { ref code, .. }) if code == "nested_parent_not_candidate"
    ));
    assert_eq!(cache.report().container_consultations, consultations_before);

    // All 6 pass -> FactsCache HIT charges 0 archive_entries and 0 entry_bytes.
    let mut hit_b = Budget::new(Limits {
        archive_entries: 0,
        entry_bytes: 0,
        read_bytes: 0,
        ..limits()
    })
    .with_facts_cache(cache.clone());
    let hit_child = root_handle
        .open_child_container_facts(&valid_step, &mut hit_b)
        .expect("warm cache hit");
    assert_eq!(hit_child.origin(), inner_origin);
    assert_eq!(
        cache.report().container_consultations,
        consultations_before + 1
    );
    assert_eq!(hit_b.usage().archive_entries, 0);
    assert_eq!(hit_b.usage().entry_bytes, 0);

    // Without FactsCache: opens directly from parent with ONLY the child's own 3 directory entries
    // (0 root rescan!).
    let mut cold_b = budget();
    let cold_child = root_handle
        .open_child_container_facts(&valid_step, &mut cold_b)
        .expect("cold open child from parent");
    assert_eq!(cold_child.origin(), inner_origin);
    assert_eq!(
        cold_b.usage().archive_entries,
        3,
        "child open must parse only the child's 3 entries without rescanning the 4-entry root"
    );

    // And depth-2 grandchild opens cleanly from child handle with only grandchild's 1 entry!
    let deep_step = &tree.containers[2].origin.steps[1];
    let mut deep_b = budget();
    let deep_child = cold_child
        .open_child_container_facts(deep_step, &mut deep_b)
        .expect("open grandchild");
    assert_eq!(deep_child.origin(), &tree.containers[2].origin);
    assert_eq!(deep_b.usage().archive_entries, 1);
}

#[test]
fn enumerate_with_handle_and_tree_root_handle_avoid_parent_rescan_and_return_none_on_partial() {
    let cls = minimal_class();
    let inner = zip(&[(b"p/Inner.class", &cls, STORED)]);
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..40 {
        entries.push((format!("pad/Pad{i:02}.txt"), b"x".to_vec()));
    }
    for i in 0..10 {
        entries.push((format!("WEB-INF/lib/dep{i:02}.jar"), inner.clone()));
    }
    let refs: Vec<(&[u8], &[u8], u16)> = entries
        .iter()
        .map(|(name, data)| (name.as_bytes(), data.as_slice(), STORED))
        .collect();
    let snapshot = open(zip(&refs));

    // Partial enumeration (tight archive_entries) must return `None` handle.
    let mut partial_b = Budget::new(Limits {
        archive_entries: 5,
        ..limits()
    });
    let (partial_report, partial_handle) = snapshot
        .enumerate_with_handle(&mut partial_b)
        .expect("partial enumerate returns report");
    assert!(!matches!(
        partial_report.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(partial_handle.is_none());

    // Complete `enumerate_artifact_tree_with_root_handle` charges strictly linear archive_entries:
    // 50 root entries + 10 * 1 child entries = 60, whereas legacy `enumerate_artifact_tree`
    // rescans root 0..=ordinal for each of the 10 nested jars (41+42+...+50 = 455 extra!).
    let mut linear_b = budget();
    let (linear_tree, root_handle) = snapshot
        .enumerate_artifact_tree_with_root_handle(&mut linear_b)
        .expect("linear tree enumerate");
    assert!(matches!(
        linear_tree.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(root_handle.is_some());
    assert_eq!(linear_b.usage().archive_entries, 60);

    let mut legacy_b = budget();
    let legacy_tree = snapshot
        .enumerate_artifact_tree(&mut legacy_b)
        .expect("legacy tree enumerate");
    assert_eq!(linear_tree.containers.len(), legacy_tree.containers.len());
    for (lin, leg) in linear_tree
        .containers
        .iter()
        .zip(legacy_tree.containers.iter())
    {
        assert_eq!(lin.origin, leg.origin);
        assert_eq!(lin.depth, leg.depth);
        assert_eq!(lin.entries, leg.entries);
        assert_eq!(lin.coverage, leg.coverage);
    }
    assert_eq!(linear_tree.layout_nodes, legacy_tree.layout_nodes);
    assert_eq!(linear_tree.coverage, legacy_tree.coverage);
    assert_eq!(linear_tree.diagnostics, legacy_tree.diagnostics);
    assert_eq!(legacy_b.usage().archive_entries, 60 + 455);
}
