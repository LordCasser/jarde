//! Root-JAR O(1) retained entry read parity, accounting, and R1 cross-snapshot isolation tests.

use std::io::{Cursor, Write};

use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, BudgetDimension, CancellationToken, Limits};
use jarde_reader::error::Error;
use jarde_reader::facts_cache::{FactsCache, FactsCapacity};
use jarde_reader::model::{ArchiveNameBytes, ContainerId, ContainerOrigin, SnapshotId};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};

const STORE: u16 = 0;
const DEFLATE: u16 = 8;

fn limits(value: u64) -> Limits {
    Limits {
        input_bytes: value,
        archive_entries: value,
        entry_bytes: value,
        read_bytes: value,
        class_bytes: value,
        attribute_bytes: value,
        code_bytes: value,
        result_items: value,
        output_bytes: value,
        nested_depth: value,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    }
}

fn budget() -> Budget {
    Budget::new(limits(10 * 1024 * 1024))
}

fn root_origin(snapshot: &SnapshotId) -> ContainerOrigin {
    ContainerOrigin {
        snapshot: snapshot.clone(),
        root_container: ContainerId("root".into()),
        steps: Vec::new(),
    }
}

fn open_snapshot(bytes: Vec<u8>) -> (ArtifactSnapshot, Budget) {
    let mut b = budget();
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes), &mut b).unwrap();
    (snapshot, b)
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
                .unwrap();
            if *method == DEFLATE {
                let encoder =
                    flate2::write::DeflateEncoder::new(&mut entry, flate2::Compression::default());
                let mut writer = config.wrap(encoder);
                writer.write_all(data).unwrap();
                let (encoder, descriptor) = writer.finish().unwrap();
                encoder.finish().unwrap();
                entry.finish(descriptor).unwrap();
            } else {
                let mut writer = config.wrap(&mut entry);
                writer.write_all(data).unwrap();
                let (_, descriptor) = writer.finish().unwrap();
                entry.finish(descriptor).unwrap();
            }
        }
        archive.finish().unwrap();
    }
    output.into_inner()
}

#[test]
fn root_retained_entry_reads_match_direct_parity_and_charge_zero_archive_entries() {
    let archive = zip(&[
        (b"a/First.class", b"first-class-bytes", STORE),
        (
            b"b/Second.class",
            b"second-class-bytes-with-deflate-compression-payload",
            DEFLATE,
        ),
        (b"c/Third.txt", b"third-stored-resource-payload", STORE),
        (
            b"d/Fourth.txt",
            b"fourth-deflated-resource-payload-repeating-repeating",
            DEFLATE,
        ),
    ]);
    let (snapshot, mut setup_budget) = open_snapshot(archive);
    let report = snapshot.enumerate(&mut setup_budget).unwrap();
    assert_eq!(report.entries.len(), 4);

    let cache = FactsCache::current(FactsCapacity::new(16, 1 << 20));
    let root = root_origin(snapshot.id());
    let mut warm_setup = budget().with_facts_cache(cache.clone());
    let _ = snapshot
        .container_candidates(&root, b"d/Fourth.txt", &mut warm_setup)
        .unwrap();
    assert_eq!(cache.report().containers, 1);

    // Compare warm retained reads against cache-OFF direct reads for both STORE and DEFLATE
    // entries at non-zero ordinals.
    for entry in [&report.entries[1], &report.entries[2], &report.entries[3]] {
        let mut off_analysis_budget = budget();
        let off_analysis = snapshot
            .read_retained_entry_for_analysis(entry, &mut off_analysis_budget)
            .unwrap();
        let mut on_analysis_budget = Budget::new(Limits {
            archive_entries: 0,
            output_bytes: 0,
            ..limits(10 * 1024 * 1024)
        })
        .with_facts_cache(cache.clone());
        let on_analysis = snapshot
            .read_retained_entry_for_analysis(entry, &mut on_analysis_budget)
            .unwrap();

        assert_eq!(on_analysis.entry, off_analysis.entry);
        assert_eq!(on_analysis.bytes, off_analysis.bytes);
        assert_eq!(on_analysis.content_digest, off_analysis.content_digest);
        assert_eq!(
            off_analysis_budget.usage().archive_entries,
            entry.id.ordinal + 1
        );
        assert_eq!(on_analysis_budget.usage().archive_entries, 0);
        assert_eq!(on_analysis_budget.usage().output_bytes, 0);
        assert_eq!(
            on_analysis_budget.usage().entry_bytes,
            off_analysis_budget.usage().entry_bytes
        );
        assert_eq!(
            on_analysis_budget.usage().read_bytes,
            off_analysis_budget.usage().read_bytes
        );

        // Hard Invariant #3: `read_entry_for_analysis` keeps its root linear scan even when
        // root `ContainerFacts` is retained in `FactsCache`.
        let mut linear_budget = budget().with_facts_cache(cache.clone());
        let linear = snapshot
            .read_entry_for_analysis(entry, &mut linear_budget)
            .unwrap();
        assert_eq!(linear.bytes, off_analysis.bytes);
        assert_eq!(linear_budget.usage().archive_entries, entry.id.ordinal + 1);

        // `read_entry` uses `CallerOutput` accounting (`output_bytes == uncompressed_size`) and
        // avoids scanning the central directory on a warm hit.
        let mut off_caller_budget = budget();
        let off_caller = snapshot.read_entry(entry, &mut off_caller_budget).unwrap();
        let mut on_caller_budget = Budget::new(Limits {
            archive_entries: 0,
            ..limits(10 * 1024 * 1024)
        })
        .with_facts_cache(cache.clone());
        let on_caller = snapshot.read_entry(entry, &mut on_caller_budget).unwrap();

        assert_eq!(on_caller.entry, off_caller.entry);
        assert_eq!(on_caller.bytes, off_caller.bytes);
        assert_eq!(on_caller.content_digest, off_caller.content_digest);
        assert_eq!(
            off_caller_budget.usage().archive_entries,
            entry.id.ordinal + 1
        );
        assert_eq!(on_caller_budget.usage().archive_entries, 0);
        assert_eq!(
            on_caller_budget.usage().output_bytes,
            entry.uncompressed_size
        );
        assert_eq!(
            on_caller_budget.usage().output_bytes,
            off_caller_budget.usage().output_bytes
        );
        assert_eq!(
            on_caller_budget.usage().entry_bytes,
            off_caller_budget.usage().entry_bytes
        );
        assert_eq!(
            on_caller_budget.usage().read_bytes,
            off_caller_budget.usage().read_bytes
        );

        // `CallerOutput` still refuses when `output_bytes` limit is 0 on a warm hit.
        let mut zero_out = Budget::new(Limits {
            archive_entries: 0,
            output_bytes: 0,
            ..limits(10 * 1024 * 1024)
        })
        .with_facts_cache(cache.clone());
        assert!(matches!(
            snapshot.read_entry(entry, &mut zero_out),
            Err(Error::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes,
                ..
            })
        ));
    }

    // Error parity between cache-OFF and warm cache-ON for locator/metadata/ordinal/cancel.
    let target = &report.entries[3];
    let mut wrong_name = target.clone();
    wrong_name.id.raw_name = ArchiveNameBytes(b"wrong/Name.txt".to_vec());
    let mut wrong_local = target.clone();
    wrong_local.layout.local_header_offset += 1;
    let mut wrong_central = target.clone();
    wrong_central.layout.central_header_offset += 1;
    let mut wrong_size = target.clone();
    wrong_size.uncompressed_size = 0;
    let mut absent = target.clone();
    absent.id.ordinal = 99;

    for (forged, expected_code) in [
        (&wrong_name, "entry_locator_mismatch"),
        (&wrong_local, "entry_locator_mismatch"),
        (&wrong_central, "entry_locator_mismatch"),
        (&wrong_size, "entry_metadata_mismatch"),
        (&absent, "entry_not_found"),
    ] {
        for use_cache in [false, true] {
            let mut b_analysis = if use_cache {
                budget().with_facts_cache(cache.clone())
            } else {
                budget()
            };
            assert!(
                matches!(
                    snapshot.read_retained_entry_for_analysis(forged, &mut b_analysis),
                    Err(Error::InvalidInput { ref code, .. }) if code == expected_code
                ),
                "analysis expected {expected_code} (use_cache={use_cache})"
            );
            let mut b_caller = if use_cache {
                budget().with_facts_cache(cache.clone())
            } else {
                budget()
            };
            assert!(
                matches!(
                    snapshot.read_entry(forged, &mut b_caller),
                    Err(Error::InvalidInput { ref code, .. }) if code == expected_code
                ),
                "caller expected {expected_code} (use_cache={use_cache})"
            );
        }
    }

    // Pre-cancelled budget must fail identically on warm hit and cache-OFF.
    for use_cache in [false, true] {
        let token = CancellationToken::new();
        token.cancel();
        let mut b = Budget::with_cancellation_token(limits(10 * 1024 * 1024), token);
        if use_cache {
            b = b.with_facts_cache(cache.clone());
        }
        assert!(matches!(
            snapshot.read_retained_entry_for_analysis(target, &mut b),
            Err(Error::Cancelled { .. })
        ));
        assert!(matches!(
            snapshot.read_entry(target, &mut b),
            Err(Error::Cancelled { .. })
        ));
    }

    // Corrupt CRC payload must fail with `entry_integrity` on BOTH cache-OFF and warm hit.
    let mut corrupt = zip(&[
        (b"a/Ok.txt", b"ok", STORE),
        (b"b/Bad.txt", b"corrupt-me-please", STORE),
    ]);
    let pos = corrupt
        .windows(b"corrupt-me-please".len())
        .position(|w| w == b"corrupt-me-please")
        .unwrap();
    corrupt[pos] ^= 0xff;
    let (corrupt_snap, mut corrupt_setup) = open_snapshot(corrupt);
    let corrupt_entries = corrupt_snap.enumerate(&mut corrupt_setup).unwrap().entries;
    let bad_entry = &corrupt_entries[1];
    let corrupt_cache = FactsCache::current(FactsCapacity::new(8, 1 << 20));
    let mut warm_corrupt = budget().with_facts_cache(corrupt_cache.clone());
    let _ = corrupt_snap
        .container_candidates(
            &root_origin(corrupt_snap.id()),
            b"b/Bad.txt",
            &mut warm_corrupt,
        )
        .unwrap();
    for use_cache in [false, true] {
        let mut b = if use_cache {
            budget().with_facts_cache(corrupt_cache.clone())
        } else {
            budget()
        };
        assert!(matches!(
            corrupt_snap.read_retained_entry_for_analysis(bad_entry, &mut b),
            Err(Error::InvalidInput { ref code, .. }) if code == "entry_integrity"
        ));
        let mut b2 = if use_cache {
            budget().with_facts_cache(corrupt_cache.clone())
        } else {
            budget()
        };
        assert!(matches!(
            corrupt_snap.read_entry(bad_entry, &mut b2),
            Err(Error::InvalidInput { ref code, .. }) if code == "entry_integrity"
        ));
    }

    // Hard Invariant #2: live `held_facts` (without `FactsCache`) must NOT be consulted by
    // `read_entry`, `read_entry_for_analysis`, or `read_retained_entry_for_analysis`.
    let mut hold_budget = budget();
    let _held = snapshot
        .prepared_class(&report.entries[0].id, &mut hold_budget)
        .unwrap();
    let mut no_cache_a = budget();
    let _ = snapshot
        .read_retained_entry_for_analysis(&report.entries[3], &mut no_cache_a)
        .unwrap();
    assert_eq!(no_cache_a.usage().archive_entries, 4);
    let mut no_cache_b = budget();
    let _ = snapshot
        .read_entry(&report.entries[3], &mut no_cache_b)
        .unwrap();
    assert_eq!(no_cache_b.usage().archive_entries, 4);
}

#[test]
fn r1_cross_snapshot_and_forged_root_origin_isolation_under_shared_facts_cache() {
    let archive_a = zip(&[(b"secret.txt", b"snapshot-A-secret-payload", STORE)]);
    let archive_b = zip(&[(b"public.txt", b"snapshot-B-public-payload", STORE)]);
    let (snap_a, mut setup_a) = open_snapshot(archive_a);
    let (snap_b, mut setup_b) = open_snapshot(archive_b);
    assert_ne!(snap_a.id(), snap_b.id());

    let entry_a = snap_a.enumerate(&mut setup_a).unwrap().entries.remove(0);
    let entry_b = snap_b.enumerate(&mut setup_b).unwrap().entries.remove(0);

    let shared_cache = FactsCache::current(FactsCapacity::new(16, 1 << 20));
    // Retain A's root ContainerFacts in the shared FactsCache.
    let mut warm_a = budget().with_facts_cache(shared_cache.clone());
    let _ = snap_a
        .container_candidates(&root_origin(snap_a.id()), b"secret.txt", &mut warm_a)
        .unwrap();
    let hits_before = shared_cache.report().container_hits;

    // Cross-snapshot attack: calling B with entry_from_A under shared cache holding A's facts
    // MUST fail with `entry_snapshot_mismatch` and NEVER consult or return A's bytes.
    let mut b1 = budget().with_facts_cache(shared_cache.clone());
    assert!(matches!(
        snap_b.read_entry(&entry_a, &mut b1),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));
    assert_eq!(b1.usage().archive_entries, 0);
    assert_eq!(b1.usage().read_bytes, 0);
    assert_eq!(b1.usage().entry_bytes, 0);

    let mut b2 = budget().with_facts_cache(shared_cache.clone());
    assert!(matches!(
        snap_b.read_retained_entry_for_analysis(&entry_a, &mut b2),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));
    assert_eq!(b2.usage().archive_entries, 0);
    assert_eq!(b2.usage().read_bytes, 0);
    assert_eq!(b2.usage().entry_bytes, 0);
    assert_eq!(
        shared_cache.report().container_hits,
        hits_before,
        "R1 must reject foreign snapshot entries before consulting FactsCache"
    );

    // Standalone CLASS snapshot must also reject entry_from_A with `entry_snapshot_mismatch`.
    let (standalone, _) = open_snapshot(vec![0xca, 0xfe, 0xba, 0xbe, 1]);
    let mut b_standalone = budget().with_facts_cache(shared_cache.clone());
    assert!(matches!(
        standalone.read_entry(&entry_a, &mut b_standalone),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));
    assert!(matches!(
        standalone.read_retained_entry_for_analysis(&entry_a, &mut b_standalone),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));

    // Forged entry with `snapshot == B.id` but wrong `root_container` MUST fail with
    // `entry_origin_mismatch` whether only A is retained, B is also retained, or cache is OFF.
    let mut forged_b = entry_b.clone();
    forged_b.id.origin.root_container = ContainerId("forged-root".into());

    // Case 1: Only A's facts retained in shared cache.
    for use_cache in [false, true] {
        let mut ba = if use_cache {
            budget().with_facts_cache(shared_cache.clone())
        } else {
            budget()
        };
        assert!(matches!(
            snap_b.read_entry(&forged_b, &mut ba),
            Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
        ));
        assert_eq!(ba.usage().archive_entries, 0);
        assert_eq!(ba.usage().read_bytes, 0);

        let mut bb = if use_cache {
            budget().with_facts_cache(shared_cache.clone())
        } else {
            budget()
        };
        assert!(matches!(
            snap_b.read_retained_entry_for_analysis(&forged_b, &mut bb),
            Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
        ));
        assert_eq!(bb.usage().archive_entries, 0);
        assert_eq!(bb.usage().read_bytes, 0);
    }

    // Case 2: Retain B's root ContainerFacts too; forged_b still fails `entry_origin_mismatch`,
    // and entry_a on snap_b still fails `entry_snapshot_mismatch`.
    let mut warm_b = budget().with_facts_cache(shared_cache.clone());
    let _ = snap_b
        .container_candidates(&root_origin(snap_b.id()), b"public.txt", &mut warm_b)
        .unwrap();
    let hits_after_b = shared_cache.report().container_hits;

    let mut bc = budget().with_facts_cache(shared_cache.clone());
    assert!(matches!(
        snap_b.read_entry(&forged_b, &mut bc),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
    ));
    assert!(matches!(
        snap_b.read_retained_entry_for_analysis(&forged_b, &mut bc),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_origin_mismatch"
    ));
    assert!(matches!(
        snap_b.read_entry(&entry_a, &mut bc),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));
    assert!(matches!(
        snap_b.read_retained_entry_for_analysis(&entry_a, &mut bc),
        Err(Error::InvalidInput { ref code, .. }) if code == "entry_snapshot_mismatch"
    ));
    assert_eq!(shared_cache.report().container_hits, hits_after_b);
}

#[test]
fn entry_cursor_retained_root_reuses_retained_root_and_preserves_direct_parity() {
    use jarde_reader::entry_cursor::ScopeEntry;
    use jarde_reader::model::CoverageState;
    use jarde_reader::view::PhysicalScope;

    let inner = zip(&[(b"nested/Leaf.class", b"leaf-bytes", STORE)]);
    let archive = zip(&[
        (b"a/Dup.txt", b"first-dup", STORE),
        (b"a/Dup.txt", b"second-dup-deflated", DEFLATE),
        (b"b/Class.class", b"class-payload", STORE),
        (b"lib/inner.jar", &inner, STORE),
    ]);
    let (snapshot, _) = open_snapshot(archive);
    let root = root_origin(snapshot.id());

    let drain = |mut cursor: jarde_reader::entry_cursor::EntryCursor, b: &mut Budget| {
        let mut entries: Vec<ScopeEntry> = Vec::new();
        while let Some(item) = cursor.next_entry(b).unwrap() {
            entries.push(item);
        }
        (
            entries,
            cursor.containers().to_vec(),
            cursor.diagnostics().to_vec(),
            cursor.coverage_state(),
        )
    };

    let cache = FactsCache::current(FactsCapacity::new(16, 1 << 20));
    let mut warm_setup = budget().with_facts_cache(cache.clone());
    let _ = snapshot
        .container_candidates(&root, b"b/Class.class", &mut warm_setup)
        .unwrap();
    assert_eq!(cache.report().containers, 1);

    // 1. `SnapshotAll`: warm retained_root cursor charges 0 `ArchiveEntries` and matches `Direct`
    //    entry-for-entry, including duplicate diagnostics, containers, and coverage.
    let mut direct_b = budget();
    let direct = drain(
        snapshot.entry_cursor(&PhysicalScope::SnapshotAll).unwrap(),
        &mut direct_b,
    );

    let mut warm_b = Budget::new(Limits {
        archive_entries: 0,
        ..limits(10 * 1024 * 1024)
    })
    .with_facts_cache(cache.clone());
    let warm = drain(
        snapshot
            .entry_cursor_retained_root(&PhysicalScope::SnapshotAll)
            .unwrap(),
        &mut warm_b,
    );
    assert_eq!(warm, direct);
    assert_eq!(warm.3, CoverageState::CompleteWithinSchema);
    assert!(
        !warm.2.is_empty(),
        "duplicate entry diagnostic must be preserved on retained root hit"
    );
    assert_eq!(direct_b.usage().archive_entries, 4);
    assert_eq!(warm_b.usage().archive_entries, 0);

    // 2. `ArtifactTree`: warm retained_root skips root directory scan (4 entries) while still
    //    descending into the nested archive and matching `Direct` identically.
    let tree_scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".into()),
    };
    let mut tree_direct_b = budget();
    let tree_direct = drain(
        snapshot.entry_cursor(&tree_scope).unwrap(),
        &mut tree_direct_b,
    );
    let mut tree_warm_b = budget().with_facts_cache(cache.clone());
    let tree_warm = drain(
        snapshot.entry_cursor_retained_root(&tree_scope).unwrap(),
        &mut tree_warm_b,
    );
    assert_eq!(tree_warm, tree_direct);
    assert_eq!(
        tree_direct_b.usage().archive_entries - tree_warm_b.usage().archive_entries,
        4,
        "retained root skips exactly the 4 root central-directory entries"
    );

    // 3. Cache-OFF: `entry_cursor_retained_root` matches `entry_cursor` including charges, and
    //    NEVER consults live `held_facts`.
    let mut hold_budget = budget();
    let _held = snapshot
        .prepared_class(&direct.0[2].entry.id, &mut hold_budget)
        .unwrap();
    let mut off_b = budget();
    let off = drain(
        snapshot
            .entry_cursor_retained_root(&PhysicalScope::SnapshotAll)
            .unwrap(),
        &mut off_b,
    );
    assert_eq!(off, direct);
    assert_eq!(
        off_b.usage().archive_entries,
        direct_b.usage().archive_entries
    );

    // 4. Pre-cancelled budget stops before opening root and declares unopened root identically.
    let token = CancellationToken::new();
    token.cancel();
    let mut cancel_direct_b =
        Budget::with_cancellation_token(limits(10 * 1024 * 1024), token.clone());
    let mut cancel_direct = snapshot.entry_cursor(&PhysicalScope::SnapshotAll).unwrap();
    assert!(matches!(
        cancel_direct.next_entry(&mut cancel_direct_b),
        Err(Error::Cancelled { .. })
    ));

    let mut cancel_warm_b = Budget::with_cancellation_token(limits(10 * 1024 * 1024), token)
        .with_facts_cache(cache.clone());
    let mut cancel_warm = snapshot
        .entry_cursor_retained_root(&PhysicalScope::SnapshotAll)
        .unwrap();
    assert!(matches!(
        cancel_warm.next_entry(&mut cancel_warm_b),
        Err(Error::Cancelled { .. })
    ));
    assert_eq!(cancel_warm.containers(), cancel_direct.containers());
    assert_eq!(cancel_warm.coverage_state(), cancel_direct.coverage_state());
}

#[test]
fn nested_war_artifact_tree_reuses_retained_containers_in_entry_and_scope_cursors() {
    use jarde_reader::entry_cursor::ScopeEntry;
    use jarde_reader::model::CoverageState;
    use jarde_reader::scope_cursor::ScopeClass;
    use jarde_reader::view::PhysicalScope;

    let deep_jar = zip(&[(b"d/Deep.class", b"deep-class-bytes", DEFLATE)]);
    let dep_a_jar = zip(&[
        (b"a/Dup.txt", b"first-dup", STORE),
        (b"a/Dup.txt", b"second-dup", DEFLATE),
        (b"a/Alpha.class", b"alpha-class-bytes", DEFLATE),
        (b"nested/deep.jar", &deep_jar, DEFLATE),
    ]);
    let dep_b_jar = zip(&[(b"b/Beta.class", b"beta-class-bytes", DEFLATE)]);
    let war = zip(&[
        (b"WEB-INF/classes/p/Web.class", b"web-class-bytes", STORE),
        (b"WEB-INF/lib/dep-a.jar", &dep_a_jar, DEFLATE),
        (b"WEB-INF/lib/dep-b.jar", &dep_b_jar, DEFLATE),
        (
            b"WEB-INF/classes/p/Sibling.class",
            b"sibling-class-bytes",
            STORE,
        ),
    ]);
    let (snapshot, _) = open_snapshot(war);
    let tree_scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".into()),
    };

    let drain_entries = |mut cursor: jarde_reader::entry_cursor::EntryCursor, b: &mut Budget| {
        let mut entries: Vec<ScopeEntry> = Vec::new();
        while let Some(item) = cursor.next_entry(b).unwrap() {
            entries.push(item);
        }
        (
            entries,
            cursor.containers().to_vec(),
            cursor.diagnostics().to_vec(),
            cursor.coverage_state(),
        )
    };
    let drain_classes = |mut cursor: jarde_reader::scope_cursor::ScopeCursor, b: &mut Budget| {
        let mut classes: Vec<ScopeClass> = Vec::new();
        while let Some(item) = cursor.next_class(b).unwrap() {
            classes.push(item);
        }
        (
            classes,
            cursor.diagnostics().to_vec(),
            cursor.coverage_state(),
        )
    };

    // Baseline Direct runs (cache OFF).
    let mut entry_direct_b = budget();
    let entry_direct = drain_entries(
        snapshot.entry_cursor(&tree_scope).unwrap(),
        &mut entry_direct_b,
    );
    let mut scope_direct_b = budget();
    let scope_direct = drain_classes(
        snapshot.scope_cursor(&tree_scope).unwrap(),
        &mut scope_direct_b,
    );
    assert_eq!(entry_direct.3, CoverageState::CompleteWithinSchema);
    assert_eq!(scope_direct.2, CoverageState::CompleteWithinSchema);
    assert!(entry_direct_b.usage().entry_bytes > 0);
    assert!(scope_direct_b.usage().entry_bytes > 0);
    assert_eq!(scope_direct.0.len(), 5); // Web, Alpha, Deep, Beta, Sibling

    // Warm the retained store with one `entry_cursor_retained_root` walk (retaining root + all
    // nested `WEB-INF/lib/*.jar` + `nested/deep.jar` containers).
    let cache = FactsCache::current(FactsCapacity::new(32, 1 << 20));
    let mut warm_setup_b = budget().with_facts_cache(cache.clone());
    let warm_setup = drain_entries(
        snapshot.entry_cursor_retained_root(&tree_scope).unwrap(),
        &mut warm_setup_b,
    );
    assert_eq!(warm_setup, entry_direct);
    assert_eq!(cache.report().containers, 4);

    // (a) Warm hit charges ZERO entry_bytes, read_bytes, and archive_entries on BOTH
    //     `entry_cursor_retained_root` and `scope_cursor_retained_root` while matching `Direct`.
    let zero_io_limits = Limits {
        archive_entries: 0,
        entry_bytes: 0,
        read_bytes: 0,
        ..limits(10 * 1024 * 1024)
    };
    let mut entry_warm_b = Budget::new(zero_io_limits.clone()).with_facts_cache(cache.clone());
    let entry_warm = drain_entries(
        snapshot.entry_cursor_retained_root(&tree_scope).unwrap(),
        &mut entry_warm_b,
    );
    assert_eq!(entry_warm, entry_direct);
    assert_eq!(entry_warm_b.usage().entry_bytes, 0);
    assert_eq!(entry_warm_b.usage().read_bytes, 0);
    assert_eq!(entry_warm_b.usage().archive_entries, 0);
    assert!(
        entry_warm.2.iter().any(|d| d.code == "duplicate_raw_name"),
        "duplicate diagnostic from retained nested jar must still be emitted via note_container"
    );

    let mut scope_warm_b = Budget::new(zero_io_limits).with_facts_cache(cache.clone());
    let scope_warm = drain_classes(
        snapshot.scope_cursor_retained_root(&tree_scope).unwrap(),
        &mut scope_warm_b,
    );
    assert_eq!(scope_warm, scope_direct);
    assert_eq!(scope_warm_b.usage().entry_bytes, 0);
    assert_eq!(scope_warm_b.usage().read_bytes, 0);
    assert_eq!(scope_warm_b.usage().archive_entries, 0);

    // (b) Tighter `NestedDepth` (`nested_depth = 1`) on warm hit MUST record subtree diagnostic
    //     for depth-2 `nested/deep.jar` and continue walking sibling `WEB-INF/lib/dep-b.jar`.
    let depth1_limits = Limits {
        nested_depth: 1,
        ..limits(10 * 1024 * 1024)
    };
    let mut entry_d1_direct_b = Budget::new(depth1_limits.clone());
    let entry_d1_direct = drain_entries(
        snapshot.entry_cursor(&tree_scope).unwrap(),
        &mut entry_d1_direct_b,
    );
    let mut entry_d1_warm_b = Budget::new(Limits {
        archive_entries: 0,
        entry_bytes: 0,
        read_bytes: 0,
        ..depth1_limits.clone()
    })
    .with_facts_cache(cache.clone());
    let entry_d1_warm = drain_entries(
        snapshot.entry_cursor_retained_root(&tree_scope).unwrap(),
        &mut entry_d1_warm_b,
    );
    assert_eq!(entry_d1_warm, entry_d1_direct);
    assert_eq!(entry_d1_warm.3, CoverageState::Partial);
    assert!(
        entry_d1_warm
            .0
            .iter()
            .any(|e| e.entry.id.raw_name.0 == b"b/Beta.class"),
        "sibling dep-b.jar must still be walked after depth-2 NestedDepth refusal"
    );
    assert!(
        !entry_d1_warm
            .0
            .iter()
            .any(|e| e.entry.id.raw_name.0 == b"d/Deep.class"),
        "depth-2 container must not be walked under nested_depth=1"
    );
    assert!(
        entry_d1_warm
            .2
            .iter()
            .any(|d| d.code.contains("nested_depth")),
        "expected nested_depth diagnostic, got {:?}",
        entry_d1_warm.2
    );

    let mut scope_d1_direct_b = Budget::new(depth1_limits.clone());
    let scope_d1_direct = drain_classes(
        snapshot.scope_cursor(&tree_scope).unwrap(),
        &mut scope_d1_direct_b,
    );
    let mut scope_d1_warm_b = Budget::new(Limits {
        archive_entries: 0,
        entry_bytes: 0,
        read_bytes: 0,
        ..depth1_limits
    })
    .with_facts_cache(cache);
    let scope_d1_warm = drain_classes(
        snapshot.scope_cursor_retained_root(&tree_scope).unwrap(),
        &mut scope_d1_warm_b,
    );
    assert_eq!(scope_d1_warm, scope_d1_direct);
    assert_eq!(scope_d1_warm.2, CoverageState::Partial);
    assert!(
        scope_d1_warm.0.iter().any(|c| {
            c.entry
                .as_ref()
                .is_some_and(|e| e.raw_name.0 == b"b/Beta.class")
        }),
        "sibling dep-b.jar must still be walked by scope_cursor_retained_root"
    );
    assert!(
        !scope_d1_warm.0.iter().any(|c| {
            c.entry
                .as_ref()
                .is_some_and(|e| e.raw_name.0 == b"d/Deep.class")
        }),
        "depth-2 container must not be walked under nested_depth=1"
    );
    assert!(
        scope_d1_warm
            .1
            .iter()
            .any(|d| d.code.contains("nested_depth")),
        "expected nested_depth diagnostic, got {:?}",
        scope_d1_warm.1
    );

    // (c) Cache-OFF parity with `Direct` (never consulting unrelated live `held_facts`).
    let mut hold_b = budget();
    let mut holder = snapshot.scope_cursor(&tree_scope).unwrap();
    let _ = holder.next_class(&mut hold_b).unwrap();
    let _held_root = holder.container_facts().unwrap();

    let mut entry_off_b = budget();
    let entry_off = drain_entries(
        snapshot.entry_cursor_retained_root(&tree_scope).unwrap(),
        &mut entry_off_b,
    );
    assert_eq!(entry_off, entry_direct);
    assert_eq!(
        entry_off_b.usage().entry_bytes,
        entry_direct_b.usage().entry_bytes
    );
    assert_eq!(
        entry_off_b.usage().archive_entries,
        entry_direct_b.usage().archive_entries
    );

    let mut scope_off_b = budget();
    let scope_off = drain_classes(
        snapshot.scope_cursor_retained_root(&tree_scope).unwrap(),
        &mut scope_off_b,
    );
    assert_eq!(scope_off, scope_direct);
    assert_eq!(
        scope_off_b.usage().entry_bytes,
        scope_direct_b.usage().entry_bytes
    );
    assert_eq!(
        scope_off_b.usage().archive_entries,
        scope_direct_b.usage().archive_entries
    );
}
