//! End-to-end tests for pushdown filtering and bounded pagination in
//! [`Engine::list_class_candidates_filtered`] and [`Engine::list_class_declarations_filtered`].

use std::io::{Cursor, Write};

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};

const STORED: u16 = 0;

fn zip_raw_entries(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(STORED))
                .start()
                .expect("start zip entry");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(data).expect("write zip entry");
            let (_, descriptor) = writer.finish().expect("finish zip writer");
            entry.finish(descriptor).expect("finish zip entry");
        }
        archive.finish().expect("finish zip archive");
    }
    output.into_inner()
}

fn minimal_class(this_class: &[u8]) -> Vec<u8> {
    let object = b"java/lang/Object";
    let mut bytes = 0xcafe_babe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&5_u16.to_be_bytes());
    // #1 Utf8 this_class
    bytes.push(1);
    bytes.extend_from_slice(&u16::try_from(this_class.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(this_class);
    // #2 Class #1
    bytes.extend_from_slice(&[7, 0, 1]);
    // #3 Utf8 java/lang/Object
    bytes.push(1);
    bytes.extend_from_slice(&u16::try_from(object.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(object);
    // #4 Class #3
    bytes.extend_from_slice(&[7, 0, 3]);
    bytes.extend_from_slice(&0x0021_u16.to_be_bytes()); // public super
    bytes.extend_from_slice(&2_u16.to_be_bytes()); // this
    bytes.extend_from_slice(&4_u16.to_be_bytes()); // super
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // fields
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // methods
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // attributes
    bytes
}

fn open_bytes(bytes: Vec<u8>) -> ArtifactSnapshot {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("default task budget");
    engine
        .open(ArtifactInput::bytes(bytes), &mut budget)
        .expect("open snapshot")
}

fn tree_scope(snapshot: &ArtifactSnapshot) -> PhysicalScope {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("default task budget");
    let tree = engine
        .enumerate_artifact_tree(snapshot, &mut budget)
        .expect("enumerate artifact tree");
    PhysicalScope::ArtifactTree {
        root_container: tree.containers[0].origin.root_container.clone(),
    }
}

fn build_large_jar() -> (Vec<u8>, u64, u64) {
    let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    entries.push((
        b"META-INF/MANIFEST.MF".to_vec(),
        b"Manifest-Version: 1.0\r\n".to_vec(),
    ));
    entries.push((b"config/app.properties".to_vec(), b"k=v\n".to_vec()));

    // 5 default-package classes (including module-info)
    entries.push((b"module-info.class".to_vec(), minimal_class(b"module-info")));
    for i in 0..4 {
        let name = format!("Root{i}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }

    // Interleave org/other/pad classes with com/acme/service and com/acme/service/sub
    for i in 0..100 {
        let name = format!("org/other/pad/PadA{i:03}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }

    // 45 direct com/acme/service/* classes (including package-info)
    entries.push((
        b"com/acme/service/package-info.class".to_vec(),
        minimal_class(b"com/acme/service/package-info"),
    ));
    for i in 0..44 {
        let name = format!("com/acme/service/Service{i:02}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }

    for i in 0..70 {
        let name = format!("org/other/pad/PadB{i:03}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }

    // 30 nested subpackage com/acme/service/sub/* classes
    for i in 0..30 {
        let name = format!("com/acme/service/sub/Sub{i:02}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }

    for i in 0..100 {
        let name = format!("org/other/pad/PadC{i:03}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }

    entries.push((b"README.txt".to_vec(), b"hello\n".to_vec()));

    let total_entries = u64::try_from(entries.len()).unwrap();
    let total_classes = 5 + 100 + 45 + 70 + 30 + 100; // 350 classes
    assert_eq!(total_entries, total_classes + 3);
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_slice()))
        .collect();
    (zip_raw_entries(&refs), total_entries, total_classes)
}

#[test]
fn large_jar_prefix_and_package_pushdown_only_reads_window_class_headers() {
    let (jar, total_entries, total_classes) = build_large_jar();
    let snapshot = open_bytes(jar);
    let engine = Engine::new();

    // 1. Prefix filter with limit = 10 on 350-class JAR (75 match `com.acme.service.`)
    let prefix_filter = ClassListingFilter {
        prefix: Some("com.acme.service.".to_owned()),
        ..ClassListingFilter::default()
    };
    let mut budget = task_budget(&[]).unwrap();
    let page = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &prefix_filter,
            &ClassListingPage {
                offset: 0,
                limit: Some(10),
            },
            &mut budget,
        )
        .expect("prefix paged declarations");

    assert_eq!(page.items.len(), 10);
    assert_eq!(page.total_candidates, total_classes);
    assert_eq!(page.matched_candidates, None);
    assert_eq!(page.offset, 0);
    assert!(page.has_more);
    assert_eq!(page.next_offset, Some(10));
    assert!(page.unconfirmed.is_empty());
    assert!(matches!(page.execution, ExecutionReport::Complete { .. }));
    assert_eq!(
        page.coverage.artifact_structural.state,
        CoverageState::Partial
    );
    assert!(
        page.coverage
            .artifact_structural
            .skipped
            .iter()
            .any(|r| r.label == "class_declarations" && r.start < r.end && r.end == total_classes),
        "paginated partial coverage must record the unexamined suffix: {:?}",
        page.coverage
    );
    assert_eq!(
        budget.usage().class_headers,
        10,
        "CandidatePath pushdown must read strictly 10 headers (not 11, not 75, not 350)"
    );
    assert_eq!(
        budget.usage().archive_entries,
        total_entries,
        "archive enumeration must stay strictly O(N)"
    );

    // 2. Direct package filter excludes subpackage `com/acme/service/sub/*`
    let pkg_filter = ClassListingFilter {
        package: Some("com.acme.service".to_owned()),
        ..ClassListingFilter::default()
    };
    let mut pkg_budget = task_budget(&[]).unwrap();
    let pkg_page = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &pkg_filter,
            &ClassListingPage {
                offset: 0,
                limit: Some(10),
            },
            &mut pkg_budget,
        )
        .expect("package paged declarations");
    assert_eq!(pkg_page.items.len(), 10);
    assert_eq!(pkg_budget.usage().class_headers, 10);
    assert!(pkg_page.has_more);
    assert_eq!(pkg_page.next_offset, Some(10));
    assert_eq!(
        pkg_page.items[0].declaration.this_class.raw().0,
        b"com/acme/service/package-info"
    );

    let mut pkg_all_budget = task_budget(&[]).unwrap();
    let pkg_all = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &pkg_filter,
            &ClassListingPage::default(),
            &mut pkg_all_budget,
        )
        .expect("full package declarations");
    assert_eq!(pkg_all.items.len(), 45);
    assert_eq!(pkg_all.matched_candidates, Some(45));
    assert!(!pkg_all.has_more);
    assert_eq!(pkg_all.next_offset, None);
    assert_eq!(pkg_all_budget.usage().class_headers, 45);
    assert_eq!(
        pkg_all.coverage.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );
    assert!(pkg_all.items.iter().all(|item| {
        let name = item.declaration.this_class.to_unicode().unwrap();
        let rest = name
            .strip_prefix("com/acme/service/")
            .expect("direct package member");
        !rest.contains('/')
    }));

    // 3. Default package filter (`package: Some("")`) matches only root-level classes + module-info
    let default_pkg_filter = ClassListingFilter {
        package: Some(String::new()),
        ..ClassListingFilter::default()
    };
    let mut def_budget = task_budget(&[]).unwrap();
    let def_listing = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &default_pkg_filter,
            &ClassListingPage::default(),
            &mut def_budget,
        )
        .expect("default package declarations");
    let def_names: Vec<String> = def_listing
        .items
        .iter()
        .map(|i| i.declaration.this_class.to_unicode().unwrap())
        .collect();
    assert_eq!(
        def_names,
        vec!["module-info", "Root0", "Root1", "Root2", "Root3"]
    );
    assert_eq!(def_listing.matched_candidates, Some(5));
    assert_eq!(def_budget.usage().class_headers, 5);
    assert!(!def_listing.has_more);
    assert_eq!(
        def_listing.coverage.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );

    // 4. Multi-predicate AND + case-sensitive `contains`
    let and_filter = ClassListingFilter {
        prefix: Some("com.acme.".to_owned()),
        package: Some("com.acme.service".to_owned()),
        contains: Some("Service1".to_owned()),
        match_basis: ClassFilterBasis::CandidatePath,
    };
    let mut and_budget = task_budget(&[]).unwrap();
    let and_listing = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &and_filter,
            &ClassListingPage::default(),
            &mut and_budget,
        )
        .expect("AND filter declarations");
    assert_eq!(and_listing.items.len(), 10); // Service10..Service19
    assert_eq!(and_listing.matched_candidates, Some(10));
    assert_eq!(and_budget.usage().class_headers, 10);

    let wrong_case = ClassListingFilter {
        contains: Some("service1".to_owned()),
        ..and_filter
    };
    let mut wrong_case_budget = task_budget(&[]).unwrap();
    let wrong_case_listing = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &wrong_case,
            &ClassListingPage::default(),
            &mut wrong_case_budget,
        )
        .expect("case sensitive contains");
    assert!(wrong_case_listing.items.is_empty());
    assert_eq!(wrong_case_listing.matched_candidates, Some(0));
    assert_eq!(wrong_case_budget.usage().class_headers, 0);
}

#[test]
fn continuous_pagination_stitches_identically_to_full_filtered_listing_for_candidates_and_declarations()
 {
    let (jar, _, total_classes) = build_large_jar();
    let snapshot = open_bytes(jar);
    let engine = Engine::new();
    let filter = ClassListingFilter {
        prefix: Some("com/acme/service/".to_owned()),
        ..ClassListingFilter::default()
    };

    // Baseline unpaged declarations & candidates
    let full_decls = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("full filtered declarations");
    assert_eq!(full_decls.items.len(), 75);
    assert_eq!(full_decls.matched_candidates, Some(75));
    assert_eq!(
        full_decls.coverage.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );

    let full_cands = engine
        .list_class_candidates_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("full filtered candidates");
    assert_eq!(full_cands.items.len(), 75);
    assert_eq!(full_cands.total_candidates, total_classes);
    assert_eq!(full_cands.matched_candidates, Some(75));

    // Stitch declarations with both non-divisor (10) and exact-divisor (15) page limits
    for page_size in [10_usize, 15_usize] {
        let mut stitched = Vec::new();
        let mut offset = 0_usize;
        let mut pages = 0_usize;
        loop {
            pages += 1;
            let mut budget = task_budget(&[]).unwrap();
            let page = engine
                .list_class_declarations_filtered(
                    &snapshot,
                    &PhysicalScope::SnapshotAll,
                    &filter,
                    &ClassListingPage {
                        offset,
                        limit: Some(page_size),
                    },
                    &mut budget,
                )
                .expect("declaration page");
            assert_eq!(page.offset, offset);
            assert_eq!(page.total_candidates, total_classes);
            assert!(matches!(page.execution, ExecutionReport::Complete { .. }));
            assert!(page.unconfirmed.is_empty());
            assert_eq!(
                budget.usage().class_headers,
                u64::try_from(page.items.len()).unwrap(),
                "page {pages} (size={page_size}) must read strictly items.len() headers"
            );
            stitched.extend(page.items);
            if page.has_more {
                assert_eq!(page.matched_candidates, None);
                assert_eq!(page.next_offset, Some(stitched.len()));
                assert_eq!(
                    page.coverage.artifact_structural.state,
                    CoverageState::Partial
                );
                offset = page.next_offset.unwrap();
            } else {
                assert_eq!(page.next_offset, None);
                assert_eq!(page.matched_candidates, Some(75));
                assert_eq!(
                    page.coverage.artifact_structural.state,
                    CoverageState::CompleteWithinSchema
                );
                break;
            }
        }
        assert_eq!(stitched, full_decls.items);
    }

    // Stitch candidates (zero class_headers, zero resources)
    let mut stitched_cands = Vec::new();
    let mut offset = 0_usize;
    loop {
        let mut budget = task_budget(&[]).unwrap();
        let page = engine
            .list_class_candidates_filtered(
                &snapshot,
                &PhysicalScope::SnapshotAll,
                &filter,
                &ClassListingPage {
                    offset,
                    limit: Some(12),
                },
                &mut budget,
            )
            .expect("candidate page");
        assert_eq!(budget.usage().class_headers, 0);
        assert_eq!(budget.usage().class_bytes, 0);
        assert!(matches!(page.execution, ExecutionReport::Complete { .. }));
        stitched_cands.extend(page.items);
        if page.has_more {
            assert_eq!(page.matched_candidates, None);
            assert_eq!(page.next_offset, Some(stitched_cands.len()));
            assert_eq!(
                page.coverage.artifact_structural.state,
                CoverageState::Partial
            );
            offset = page.next_offset.unwrap();
        } else {
            assert_eq!(page.next_offset, None);
            assert_eq!(page.matched_candidates, Some(75));
            assert_eq!(
                page.coverage.artifact_structural.state,
                CoverageState::CompleteWithinSchema
            );
            break;
        }
    }
    assert_eq!(stitched_cands, full_cands.items);

    // Offset past all matches returns empty complete page with 0 header reads
    let mut oob_budget = task_budget(&[]).unwrap();
    let oob = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage {
                offset: 500,
                limit: Some(10),
            },
            &mut oob_budget,
        )
        .expect("out-of-range offset");
    assert!(oob.items.is_empty());
    assert_eq!(oob.matched_candidates, Some(75));
    assert!(!oob.has_more);
    assert_eq!(oob.next_offset, None);
    assert_eq!(oob_budget.usage().class_headers, 0);
    assert_eq!(
        oob.coverage.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );
}

#[test]
fn multi_origin_war_and_layout_prefixes_preserve_distinct_definitions() {
    let shared_bytes = minimal_class(b"com/app/Shared");
    let nested_only = minimal_class(b"com/app/OnlyNested");
    let boot_only = minimal_class(b"com/app/BootOnly");
    let mr_only = minimal_class(b"com/app/MrOnly");
    let nested_jar = zip_raw_entries(&[
        (b"com/app/Shared.class", &shared_bytes),
        (b"com/app/OnlyNested.class", &nested_only),
    ]);
    let war = zip_raw_entries(&[
        (b"META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\n"),
        (b"WEB-INF/classes/com/app/Shared.class", &shared_bytes),
        (
            b"WEB-INF/classes/META-INF/versions/17/com/app/Shared.class",
            &shared_bytes,
        ),
        (b"BOOT-INF/classes/com/app/BootOnly.class", &boot_only),
        (b"META-INF/versions/21/com/app/MrOnly.class", &mr_only),
        (b"WEB-INF/lib/nested.jar", &nested_jar),
    ]);

    let snapshot = open_bytes(war);
    let scope = tree_scope(&snapshot);
    let engine = Engine::new();

    // All 6 definitions live in normalized package `com.app`
    let pkg_filter = ClassListingFilter {
        package: Some("com.app".to_owned()),
        ..ClassListingFilter::default()
    };
    let all_pkg = engine
        .list_class_declarations_filtered(
            &snapshot,
            &scope,
            &pkg_filter,
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("war package declarations");
    assert_eq!(all_pkg.total_candidates, 6);
    assert_eq!(all_pkg.matched_candidates, Some(6));
    assert_eq!(all_pkg.items.len(), 6);

    // Filtering for `Shared` preserves all 3 physical definitions across origins/versions
    let shared_filter = ClassListingFilter {
        package: Some("com.app".to_owned()),
        contains: Some("Shared".to_owned()),
        ..ClassListingFilter::default()
    };
    let mut p1_budget = task_budget(&[]).unwrap();
    let page1 = engine
        .list_class_declarations_filtered(
            &snapshot,
            &scope,
            &shared_filter,
            &ClassListingPage {
                offset: 0,
                limit: Some(2),
            },
            &mut p1_budget,
        )
        .expect("shared page 1");
    assert_eq!(page1.items.len(), 2);
    assert_eq!(p1_budget.usage().class_headers, 2);
    assert!(page1.has_more);
    assert_eq!(page1.next_offset, Some(2));

    let mut p2_budget = task_budget(&[]).unwrap();
    let page2 = engine
        .list_class_declarations_filtered(
            &snapshot,
            &scope,
            &shared_filter,
            &ClassListingPage {
                offset: 2,
                limit: Some(2),
            },
            &mut p2_budget,
        )
        .expect("shared page 2");
    assert_eq!(page2.items.len(), 1);
    assert_eq!(p2_budget.usage().class_headers, 1);
    assert!(!page2.has_more);
    assert_eq!(page2.matched_candidates, Some(3));

    let all_shared: Vec<ClassDeclarationItem> =
        page1.items.into_iter().chain(page2.items).collect();
    assert_eq!(all_shared.len(), 3);
    assert_ne!(all_shared[0].definition, all_shared[1].definition);
    assert_ne!(all_shared[1].definition, all_shared[2].definition);
    assert_ne!(all_shared[0].definition, all_shared[2].definition);
    assert!(
        all_shared
            .iter()
            .any(|item| !item.definition.entry().unwrap().origin.steps.is_empty()),
        "nested JAR definition must remain distinct from root WAR definitions"
    );
}

#[test]
fn declared_name_basis_matches_mismatched_path_and_stops_on_probe() {
    let wrong_declares_real = minimal_class(b"q/Real");
    let right_p = minimal_class(b"p/Right");
    let other_q = minimal_class(b"q/Other");
    let extra_z = minimal_class(b"z/Tail");
    let jar = zip_raw_entries(&[
        (b"p/Wrong.class", &wrong_declares_real),
        (b"p/Right.class", &right_p),
        (b"q/Other.class", &other_q),
        (b"z/Tail.class", &extra_z),
    ]);
    let snapshot = open_bytes(jar);
    let engine = Engine::new();

    // CandidatePath with prefix `p.` matches `p/Wrong.class` (preserving PathNameDiffers + warning)
    // and skips `q/Other.class` and `z/Tail.class`.
    let path_filter = ClassListingFilter {
        prefix: Some("p.".to_owned()),
        match_basis: ClassFilterBasis::CandidatePath,
        ..ClassListingFilter::default()
    };
    let mut path_budget = task_budget(&[]).unwrap();
    let by_path = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &path_filter,
            &ClassListingPage::default(),
            &mut path_budget,
        )
        .expect("candidate_path filter");
    assert_eq!(by_path.items.len(), 2);
    assert_eq!(path_budget.usage().class_headers, 2);
    assert_eq!(by_path.items[0].declaration.this_class.raw().0, b"q/Real");
    assert_eq!(
        by_path.items[0].binding,
        ClassNameBinding::PathNameDiffers {
            path_name: ArchiveNameBytes(b"p/Wrong".to_vec())
        }
    );
    assert!(
        by_path
            .diagnostics
            .iter()
            .any(|d| d.code == "navigation_path_name_mismatch")
    );
    assert!(matches!(
        by_path.execution,
        ExecutionReport::Complete { .. }
    ));

    // DeclaredName with prefix `q.` matches `p/Wrong.class` (declaring `q/Real`) and `q/Other.class`.
    // With limit = 1, stops immediately after probing `q/Other.class` (does NOT read `z/Tail.class`).
    let declared_filter = ClassListingFilter {
        prefix: Some("q.".to_owned()),
        match_basis: ClassFilterBasis::DeclaredName,
        ..ClassListingFilter::default()
    };
    let mut dec_p1_budget = task_budget(&[]).unwrap();
    let dec_p1 = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &declared_filter,
            &ClassListingPage {
                offset: 0,
                limit: Some(1),
            },
            &mut dec_p1_budget,
        )
        .expect("declared_name page 1");
    assert_eq!(dec_p1.items.len(), 1);
    assert_eq!(dec_p1.items[0].declaration.this_class.raw().0, b"q/Real");
    assert_eq!(
        dec_p1.items[0].binding,
        ClassNameBinding::PathNameDiffers {
            path_name: ArchiveNameBytes(b"p/Wrong".to_vec())
        }
    );
    assert!(
        dec_p1
            .diagnostics
            .iter()
            .any(|d| d.code == "navigation_path_name_mismatch")
    );
    assert!(dec_p1.has_more);
    assert_eq!(dec_p1.next_offset, Some(1));
    assert_eq!(dec_p1.matched_candidates, None);
    assert_eq!(
        dec_p1_budget.usage().class_headers,
        3,
        "DeclaredName must stop after probing q/Other and never read z/Tail"
    );
    assert!(matches!(dec_p1.execution, ExecutionReport::Complete { .. }));
    assert_eq!(
        dec_p1.coverage.artifact_structural.state,
        CoverageState::Partial
    );

    // Page 2 finishes cleanly
    let dec_p2 = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &declared_filter,
            &ClassListingPage {
                offset: 1,
                limit: Some(1),
            },
            &mut task_budget(&[]).unwrap(),
        )
        .expect("declared_name page 2");
    assert_eq!(dec_p2.items.len(), 1);
    assert_eq!(dec_p2.items[0].declaration.this_class.raw().0, b"q/Other");
    assert!(!dec_p2.has_more);
    assert_eq!(dec_p2.next_offset, None);
    assert_eq!(dec_p2.matched_candidates, Some(2));
    assert_eq!(
        dec_p2.coverage.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );
}

#[test]
fn standalone_class_and_validation_errors_and_non_utf8_paths() {
    let engine = Engine::new();
    let standalone = open_bytes(minimal_class(b"com/solo/Only"));

    // 1. limit == Some(0) rejected before touching budget
    let mut zero_budget = task_budget(&[]).unwrap();
    let err = engine
        .list_class_candidates_filtered(
            &standalone,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter::default(),
            &ClassListingPage {
                offset: 0,
                limit: Some(0),
            },
            &mut zero_budget,
        )
        .expect_err("limit = 0 must fail");
    assert!(matches!(
        err,
        Error::InvalidInput { ref code, .. } if code == "invalid_page_limit"
    ));
    assert_eq!(zero_budget.usage().class_headers, 0);

    let err = engine
        .list_class_declarations_filtered(
            &standalone,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter::default(),
            &ClassListingPage {
                offset: 0,
                limit: Some(0),
            },
            &mut zero_budget,
        )
        .expect_err("limit = 0 must fail for declarations");
    assert!(matches!(
        err,
        Error::InvalidInput { ref code, .. } if code == "invalid_page_limit"
    ));

    // 2. Candidate listing rejects DeclaredName basis
    let err = engine
        .list_class_candidates_filtered(
            &standalone,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter {
                match_basis: ClassFilterBasis::DeclaredName,
                ..ClassListingFilter::default()
            },
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect_err("candidate listing must reject DeclaredName");
    assert!(matches!(
        err,
        Error::InvalidInput { ref code, .. } if code == "candidate_listing_declared_filter_unsupported"
    ));

    // 3. StandaloneClass candidate listing rejects non-empty path filter, accepts empty filter
    let err = engine
        .list_class_candidates_filtered(
            &standalone,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter {
                prefix: Some("com.solo".to_owned()),
                ..ClassListingFilter::default()
            },
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect_err("standalone candidate listing must reject non-empty filter");
    assert!(matches!(
        err,
        Error::InvalidInput { ref code, .. } if code == "standalone_class_path_filter_unsupported"
    ));

    let cand_ok = engine
        .list_class_candidates_filtered(
            &standalone,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter::default(),
            &ClassListingPage {
                offset: 0,
                limit: Some(1),
            },
            &mut task_budget(&[]).unwrap(),
        )
        .expect("standalone empty filter succeeds");
    assert_eq!(
        cand_ok.items,
        vec![PhysicalClassLocation::StandaloneRoot {
            snapshot: standalone.id().clone()
        }]
    );
    assert_eq!(cand_ok.total_candidates, 1);
    assert_eq!(cand_ok.matched_candidates, Some(1));
    assert!(!cand_ok.has_more);
    assert_eq!(cand_ok.next_offset, None);

    let cand_skipped = engine
        .list_class_candidates_filtered(
            &standalone,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter::default(),
            &ClassListingPage {
                offset: 1,
                limit: Some(1),
            },
            &mut task_budget(&[]).unwrap(),
        )
        .expect("standalone offset 1");
    assert!(cand_skipped.items.is_empty());
    assert_eq!(cand_skipped.matched_candidates, Some(1));
    assert!(!cand_skipped.has_more);

    // 4. StandaloneClass declaration listing filters by declared this_class in BOTH match_basis modes
    for basis in [
        ClassFilterBasis::CandidatePath,
        ClassFilterBasis::DeclaredName,
    ] {
        let hit = engine
            .list_class_declarations_filtered(
                &standalone,
                &PhysicalScope::SnapshotAll,
                &ClassListingFilter {
                    package: Some("com.solo".to_owned()),
                    match_basis: basis,
                    ..ClassListingFilter::default()
                },
                &ClassListingPage::default(),
                &mut task_budget(&[]).unwrap(),
            )
            .expect("standalone hit");
        assert_eq!(hit.items.len(), 1);
        assert_eq!(
            hit.items[0].declaration.this_class.raw().0,
            b"com/solo/Only"
        );
        assert_eq!(hit.matched_candidates, Some(1));
        assert!(!hit.has_more);
        assert_eq!(
            hit.coverage.artifact_structural.state,
            CoverageState::CompleteWithinSchema
        );

        let miss = engine
            .list_class_declarations_filtered(
                &standalone,
                &PhysicalScope::SnapshotAll,
                &ClassListingFilter {
                    package: Some("other.pkg".to_owned()),
                    match_basis: basis,
                    ..ClassListingFilter::default()
                },
                &ClassListingPage::default(),
                &mut task_budget(&[]).unwrap(),
            )
            .expect("standalone miss");
        assert!(miss.items.is_empty());
        assert_eq!(miss.total_candidates, 1);
        assert_eq!(miss.matched_candidates, Some(0));
        assert!(!miss.has_more);
        assert_eq!(
            miss.coverage.artifact_structural.state,
            CoverageState::CompleteWithinSchema
        );
    }

    // 5. Non-UTF-8 archive entry paths are safely filtered at the byte level without panicking
    let non_utf8_jar = zip_raw_entries(&[
        (
            b"com/raw/\xff\xfeWeird.class",
            &minimal_class(b"com/raw/Weird"),
        ),
        (b"com/raw/Normal.class", &minimal_class(b"com/raw/Normal")),
        (b"other/\x80Skip.class", &minimal_class(b"other/Skip")),
    ]);
    let raw_snapshot = open_bytes(non_utf8_jar);
    let raw_filter = ClassListingFilter {
        prefix: Some("com.raw.".to_owned()),
        package: Some("com.raw".to_owned()),
        contains: Some("Weird".to_owned()),
        match_basis: ClassFilterBasis::CandidatePath,
    };
    let raw_cands = engine
        .list_class_candidates_filtered(
            &raw_snapshot,
            &PhysicalScope::SnapshotAll,
            &raw_filter,
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("non-UTF-8 candidate listing");
    assert_eq!(raw_cands.items.len(), 1);
    assert_eq!(
        raw_cands.items[0].entry().unwrap().raw_name.0,
        b"com/raw/\xff\xfeWeird.class"
    );

    let raw_decls = engine
        .list_class_declarations_filtered(
            &raw_snapshot,
            &PhysicalScope::SnapshotAll,
            &raw_filter,
            &ClassListingPage::default(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("non-UTF-8 declaration listing");
    assert_eq!(raw_decls.items.len(), 1);
    assert_eq!(
        raw_decls.items[0].declaration.this_class.raw().0,
        b"com/raw/Weird"
    );
}

#[test]
fn in_page_budget_and_decode_stops_only_record_window_unconfirmed_and_roundtrip_json() {
    let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for i in 0..200 {
        let name = format!("com/big/Class{i:03}");
        entries.push((
            format!("{name}.class").into_bytes(),
            minimal_class(name.as_bytes()),
        ));
    }
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_slice()))
        .collect();
    let snapshot = open_bytes(zip_raw_entries(&refs));
    let engine = Engine::new();
    let filter = ClassListingFilter {
        prefix: Some("com.big.".to_owned()),
        ..ClassListingFilter::default()
    };

    // 1. CandidatePath in-page ClassHeaders budget stop at 3 of 10 (offset = 10)
    let mut tight_budget = Budget::new(Limits {
        class_headers: 3,
        ..task_limits(&[]).unwrap()
    });
    let stopped = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage {
                offset: 10,
                limit: Some(10),
            },
            &mut tight_budget,
        )
        .expect("budget stopped page");
    assert_eq!(stopped.items.len(), 3);
    assert_eq!(
        stopped.items[0].declaration.this_class.raw().0,
        b"com/big/Class010"
    );
    assert_eq!(
        stopped.items[2].declaration.this_class.raw().0,
        b"com/big/Class012"
    );
    assert_eq!(
        stopped.unconfirmed.len(),
        7,
        "unconfirmed must contain ONLY the 7 remaining candidates in the [10..20) page window, never the 180 beyond"
    );
    assert_eq!(
        stopped.unconfirmed[0].entry().unwrap().raw_name.0,
        b"com/big/Class013.class"
    );
    assert_eq!(
        stopped.unconfirmed[6].entry().unwrap().raw_name.0,
        b"com/big/Class019.class"
    );
    assert!(stopped.has_more);
    assert_eq!(stopped.next_offset, Some(13));
    assert_eq!(stopped.matched_candidates, None);
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::ClassHeaders
            },
            ..
        }
    ));
    assert_eq!(
        stopped.coverage.artifact_structural.state,
        CoverageState::Partial
    );

    // JSON round-trip of paged report and request types
    let json = serde_json::to_string(&stopped).expect("serialize paged declarations");
    let decoded: PagedClassDeclarationListing =
        serde_json::from_str(&json).expect("deserialize paged declarations");
    assert_eq!(decoded, stopped);

    // Resuming from `next_offset = Some(13)` picks up seamlessly at Class013
    let resumed = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage {
                offset: stopped.next_offset.unwrap(),
                limit: Some(5),
            },
            &mut task_budget(&[]).unwrap(),
        )
        .expect("resumed page");
    assert_eq!(resumed.items.len(), 5);
    assert_eq!(
        resumed.items[0].declaration.this_class.raw().0,
        b"com/big/Class013"
    );

    // 2. DeclaredName in-page ClassHeaders budget stop records only the attempted failing candidate
    let mut dec_tight = Budget::new(Limits {
        class_headers: 3,
        ..task_limits(&[]).unwrap()
    });
    let dec_stopped = engine
        .list_class_declarations_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter {
                match_basis: ClassFilterBasis::DeclaredName,
                ..filter.clone()
            },
            &ClassListingPage {
                offset: 0,
                limit: Some(10),
            },
            &mut dec_tight,
        )
        .expect("declared_name budget stop");
    assert_eq!(dec_stopped.items.len(), 3);
    assert_eq!(dec_stopped.unconfirmed.len(), 1);
    assert_eq!(
        dec_stopped.unconfirmed[0].entry().unwrap().raw_name.0,
        b"com/big/Class003.class"
    );
    assert!(dec_stopped.has_more);
    assert_eq!(dec_stopped.next_offset, Some(3));
    assert_eq!(dec_stopped.matched_candidates, None);

    // 3. Corrupt class inside page window stops with Failed and keeps window-bounded unconfirmed
    let mut corrupt_entries = entries;
    corrupt_entries[13].1 = b"\xca\xfe\xba\xbe\x00\x00\x00\x34".to_vec();
    let corrupt_refs: Vec<(&[u8], &[u8])> = corrupt_entries
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_slice()))
        .collect();
    let corrupt_snap = open_bytes(zip_raw_entries(&corrupt_refs));
    let corrupt_page = engine
        .list_class_declarations_filtered(
            &corrupt_snap,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage {
                offset: 10,
                limit: Some(10),
            },
            &mut task_budget(&[]).unwrap(),
        )
        .expect("corrupt class page");
    assert_eq!(corrupt_page.items.len(), 3);
    assert_eq!(corrupt_page.unconfirmed.len(), 7);
    assert_eq!(
        corrupt_page.unconfirmed[0].entry().unwrap().raw_name.0,
        b"com/big/Class013.class"
    );
    assert!(corrupt_page.has_more);
    assert_eq!(corrupt_page.next_offset, Some(13));
    assert!(matches!(
        corrupt_page.execution,
        ExecutionReport::Failed {
            reason: TerminationReason::Error { ref code },
            ..
        } if code == "classfile_decode"
    ));

    // 4. Candidate listing in-page ResultItems budget stop
    let mut cand_budget = Budget::new(Limits {
        result_items: 203, // 200 for enumerate + 3 for candidate items
        ..task_limits(&[]).unwrap()
    });
    let cand_stopped = engine
        .list_class_candidates_filtered(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &filter,
            &ClassListingPage {
                offset: 10,
                limit: Some(10),
            },
            &mut cand_budget,
        )
        .expect("candidate ResultItems stop");
    assert_eq!(cand_stopped.items.len(), 3);
    assert!(cand_stopped.has_more);
    assert_eq!(cand_stopped.next_offset, Some(13));
    assert_eq!(cand_stopped.matched_candidates, None);
    assert!(matches!(
        cand_stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::ResultItems
            },
            ..
        }
    ));
    let cand_json = serde_json::to_string(&cand_stopped).expect("serialize paged candidates");
    let cand_decoded: PagedClassCandidateListing =
        serde_json::from_str(&cand_json).expect("deserialize paged candidates");
    assert_eq!(cand_decoded, cand_stopped);
}
