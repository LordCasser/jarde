//! End-to-end linear `archive_entries` budget tests on >400-class single JARs and >200-nested-JAR
//! WARs without `FactsCache`, under the default `task_budget` (`archive_entries = 65536`).

use std::io::{Cursor, Write};
use std::slice;

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};

const STORED: u16 = 0;

fn zip_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.as_bytes().to_vec()))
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

/// Minimal valid Java 8 class file with no methods.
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

/// Minimal valid Java 8 class file declaring `public static void ping()` with empty body.
fn target_class(this_class: &[u8]) -> Vec<u8> {
    let object = b"java/lang/Object";
    let mut bytes = 0xcafe_babe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&8_u16.to_be_bytes());
    let push_utf8 = |buf: &mut Vec<u8>, s: &[u8]| {
        buf.push(1);
        buf.extend_from_slice(&u16::try_from(s.len()).unwrap().to_be_bytes());
        buf.extend_from_slice(s);
    };
    // #1 Utf8 this_class
    push_utf8(&mut bytes, this_class);
    // #2 Class #1
    bytes.extend_from_slice(&[7, 0, 1]);
    // #3 Utf8 java/lang/Object
    push_utf8(&mut bytes, object);
    // #4 Class #3
    bytes.extend_from_slice(&[7, 0, 3]);
    // #5 Utf8 ping
    push_utf8(&mut bytes, b"ping");
    // #6 Utf8 ()V
    push_utf8(&mut bytes, b"()V");
    // #7 Utf8 Code
    push_utf8(&mut bytes, b"Code");

    bytes.extend_from_slice(&0x0021_u16.to_be_bytes()); // public super
    bytes.extend_from_slice(&2_u16.to_be_bytes()); // this
    bytes.extend_from_slice(&4_u16.to_be_bytes()); // super
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // fields
    bytes.extend_from_slice(&1_u16.to_be_bytes()); // 1 method: public static void ping()
    bytes.extend_from_slice(&0x0009_u16.to_be_bytes()); // public static
    bytes.extend_from_slice(&5_u16.to_be_bytes()); // name: ping
    bytes.extend_from_slice(&6_u16.to_be_bytes()); // desc: ()V
    bytes.extend_from_slice(&1_u16.to_be_bytes()); // 1 attribute: Code
    bytes.extend_from_slice(&7_u16.to_be_bytes()); // Code
    bytes.extend_from_slice(&13_u32.to_be_bytes()); // attribute length = 2+2+4+1+2+2
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // max_stack
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // max_locals
    bytes.extend_from_slice(&1_u32.to_be_bytes()); // code_length = 1
    bytes.push(0xb1); // return
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // exception_table_length
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // code attributes_count
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // class attributes_count
    bytes
}

/// Minimal valid Java 8 class file whose `public static void run()` invokes `target.ping()V`.
fn caller_class(this_class: &[u8], target_owner: &[u8]) -> Vec<u8> {
    let object = b"java/lang/Object";
    let mut bytes = 0xcafe_babe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&13_u16.to_be_bytes());
    let push_utf8 = |buf: &mut Vec<u8>, s: &[u8]| {
        buf.push(1);
        buf.extend_from_slice(&u16::try_from(s.len()).unwrap().to_be_bytes());
        buf.extend_from_slice(s);
    };
    // #1 Utf8 this_class
    push_utf8(&mut bytes, this_class);
    // #2 Class #1
    bytes.extend_from_slice(&[7, 0, 1]);
    // #3 Utf8 java/lang/Object
    push_utf8(&mut bytes, object);
    // #4 Class #3
    bytes.extend_from_slice(&[7, 0, 3]);
    // #5 Utf8 target_owner
    push_utf8(&mut bytes, target_owner);
    // #6 Class #5
    bytes.extend_from_slice(&[7, 0, 5]);
    // #7 Utf8 ping
    push_utf8(&mut bytes, b"ping");
    // #8 Utf8 ()V
    push_utf8(&mut bytes, b"()V");
    // #9 NameAndType #7:#8
    bytes.extend_from_slice(&[12, 0, 7, 0, 8]);
    // #10 Methodref #6.#9
    bytes.extend_from_slice(&[10, 0, 6, 0, 9]);
    // #11 Utf8 run
    push_utf8(&mut bytes, b"run");
    // #12 Utf8 Code
    push_utf8(&mut bytes, b"Code");

    bytes.extend_from_slice(&0x0021_u16.to_be_bytes()); // public super
    bytes.extend_from_slice(&2_u16.to_be_bytes()); // this
    bytes.extend_from_slice(&4_u16.to_be_bytes()); // super
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // fields
    bytes.extend_from_slice(&1_u16.to_be_bytes()); // 1 method: public static void run()
    bytes.extend_from_slice(&0x0009_u16.to_be_bytes()); // public static
    bytes.extend_from_slice(&11_u16.to_be_bytes()); // name: run
    bytes.extend_from_slice(&8_u16.to_be_bytes()); // desc: ()V
    bytes.extend_from_slice(&1_u16.to_be_bytes()); // 1 attribute: Code
    bytes.extend_from_slice(&12_u16.to_be_bytes()); // Code
    bytes.extend_from_slice(&16_u32.to_be_bytes()); // attribute length = 2+2+4+4+2+2
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // max_stack
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // max_locals
    bytes.extend_from_slice(&4_u32.to_be_bytes()); // code_length = 4
    bytes.extend_from_slice(&[0xb8, 0x00, 0x0a, 0xb1]); // invokestatic #10; return
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // exception_table_length
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // code attributes_count
    bytes.extend_from_slice(&0_u16.to_be_bytes()); // class attributes_count
    bytes
}

#[test]
fn large_single_jar_over_400_classes_scans_linearly_under_default_task_budget_without_cache() {
    let engine = Engine::new();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    entries.push((
        "META-INF/MANIFEST.MF".to_owned(),
        b"Manifest-Version: 1.0\r\n".to_vec(),
    ));
    entries.push(("p/Target.class".to_owned(), target_class(b"p/Target")));
    for i in 0..418 {
        let name = format!("p/Pad{i:03}");
        entries.push((format!("{name}.class"), minimal_class(name.as_bytes())));
    }
    entries.push((
        "p/Caller.class".to_owned(),
        caller_class(b"p/Caller", b"p/Target"),
    ));
    // Place the service config at the very end (ordinal 421) so any quadratic rescan would charge
    // another 422 archive_entries.
    entries.push((
        "META-INF/services/p.Service".to_owned(),
        b"p.Caller\n".to_vec(),
    ));

    let total_entries = u64::try_from(entries.len()).unwrap();
    assert_eq!(total_entries, 422);
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar_bytes = zip_entries(&refs);

    let mut open_budget = task_budget(&[]).expect("default task budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(jar_bytes), &mut open_budget)
        .expect("open large jar");

    // 1. `Engine::list_class_declarations` (no FactsCache, default task_budget)
    let mut list_budget = task_budget(&[]).expect("default task budget");
    let listing = engine
        .list_class_declarations(&snapshot, &PhysicalScope::SnapshotAll, &mut list_budget)
        .expect("list_class_declarations");
    assert!(
        matches!(listing.execution, ExecutionReport::Complete { .. }),
        "expected Complete listing, got {:?}",
        listing.execution
    );
    assert_eq!(listing.items.len(), 420);
    assert!(listing.unconfirmed.is_empty());
    assert_eq!(
        list_budget.usage().archive_entries,
        total_entries,
        "single-JAR declaration listing must charge exact 1x central directory entries"
    );

    // 2. `Engine::query` with multiple consumers (Code + Metadata + Bootstrap + Resource)
    let mut query_budget = task_budget(&[]).expect("default task budget");
    let target_method = SymbolRef::Method {
        owner: JvmBytes(b"p/Target".to_vec()),
        name: JvmBytes(b"ping".to_vec()),
        descriptor: JvmBytes(b"()V".to_vec()),
    };
    let query_req = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: target_method.clone(),
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema::new(
            1,
            [
                ConsumerKind::Invocation,
                ConsumerKind::Field,
                ConsumerKind::Type,
                ConsumerKind::Constant,
                ConsumerKind::Signature,
                ConsumerKind::Annotation,
                ConsumerKind::InnerNest,
                ConsumerKind::Bootstrap,
                ConsumerKind::Resource,
            ],
        ),
        max_items: 0,
        cursor: None,
    };
    let query_report = engine
        .query(&snapshot, &query_req, &mut query_budget)
        .expect("multi-consumer query");
    assert!(
        matches!(query_report.execution, ExecutionReport::Complete { .. }),
        "expected Complete multi-consumer query, got {:?}",
        query_report.execution
    );
    assert_eq!(
        query_report.coverage.dimensions.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );
    assert_eq!(query_report.items.len(), 1);
    assert_eq!(
        query_budget.usage().archive_entries,
        total_entries,
        "multi-consumer Engine::query must charge exact 1x central directory entries"
    );

    // 3. `Engine::declaration_references` with multiple consumers
    let target_def = listing
        .items
        .iter()
        .find(|item| item.declaration.this_class.raw().0 == b"p/Target")
        .expect("p/Target declaration")
        .definition
        .clone();
    let env = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    }
    .build(slice::from_ref(&snapshot))
    .expect("build environment");
    let decl_query = DeclarationRefQuery {
        environment: env,
        declaration: ResolvedMemberRef {
            loader: LoaderId("app".to_owned()),
            definition: target_def,
            member: target_method,
        },
        scope: PhysicalScope::SnapshotAll,
        consumers: ConsumerSchema::new(
            1,
            [
                ConsumerKind::Invocation,
                ConsumerKind::Field,
                ConsumerKind::Type,
                ConsumerKind::Constant,
                ConsumerKind::Bootstrap,
            ],
        ),
        max_items: 0,
    };
    let mut ref_budget = task_budget(&[]).expect("default task budget");
    let ref_report = engine
        .declaration_references(slice::from_ref(&snapshot), &decl_query, &mut ref_budget)
        .expect("declaration_references");
    assert!(
        matches!(ref_report.execution, ExecutionReport::Complete { .. }),
        "expected Complete declaration_references, got {:?}",
        ref_report.execution
    );
    assert_eq!(ref_report.items.len(), 1);
    assert_eq!(ref_report.unresolved_candidates, 0);
    // Phase 1 scans 422 entries once; Phase 2 resolves the 1 hit owner (`p/Target`) linearly.
    // Total stays tiny (< 3 * total_entries) vs >178,000 quadratic under Direct.
    assert!(
        ref_budget.usage().archive_entries < total_entries * 3,
        "declaration_references archive_entries must remain linear: got {} for {total_entries} entries",
        ref_budget.usage().archive_entries
    );

    // 4. `Engine::plugins` reading the trailing `META-INF/services/p.Service` entry
    let mut plugin_budget = task_budget(&[]).expect("default task budget");
    let plugin_req = PluginRequest {
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        rules: vec![PluginSelection {
            id: "service-loader-registrations".to_owned(),
            version: "1".to_owned(),
        }],
        max_items: 0,
    };
    let plugin_report = engine
        .plugins(&snapshot, &plugin_req, &mut plugin_budget)
        .expect("plugins");
    assert!(
        matches!(plugin_report.execution, ExecutionReport::Complete { .. }),
        "expected Complete plugin scan, got {:?}",
        plugin_report.execution
    );
    assert_eq!(plugin_report.items().count(), 1);
    assert_eq!(
        plugin_budget.usage().archive_entries,
        total_entries,
        "Engine::plugins must charge exact 1x central directory entries"
    );
}

#[test]
fn large_nested_war_over_200_jars_and_400_nested_classes_scans_linearly_without_cache() {
    let engine = Engine::new();

    // Build 210 small nested JARs (1 class each) plus 1 large nested JAR (421 classes).
    let mut nested_blobs: Vec<(String, Vec<u8>)> = Vec::with_capacity(212);
    nested_blobs.push((
        "WEB-INF/classes/p/WebRoot.class".to_owned(),
        minimal_class(b"p/WebRoot"),
    ));
    for i in 0..210 {
        let cls_name = format!("p/Dep{i:03}");
        let cls_path = format!("{cls_name}.class");
        let cls_bytes = minimal_class(cls_name.as_bytes());
        let jar = zip_entries(&[(cls_path.as_str(), cls_bytes.as_slice())]);
        nested_blobs.push((format!("WEB-INF/lib/dep{i:03}.jar"), jar));
    }

    let mut big_entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(421);
    big_entries.push(("p/Target.class".to_owned(), target_class(b"p/Target")));
    for i in 0..419 {
        let name = format!("p/Big{i:03}");
        big_entries.push((format!("{name}.class"), minimal_class(name.as_bytes())));
    }
    big_entries.push((
        "p/BigCaller.class".to_owned(),
        caller_class(b"p/BigCaller", b"p/Target"),
    ));
    let big_refs: Vec<(&str, &[u8])> = big_entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let big_jar = zip_entries(&big_refs);
    nested_blobs.push(("WEB-INF/lib/big.jar".to_owned(), big_jar));

    let war_refs: Vec<(&str, &[u8])> = nested_blobs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let war_bytes = zip_entries(&war_refs);

    let root_entries = 212_u64;
    let nested_entries = 210_u64 + 421_u64;
    let total_entries = root_entries + nested_entries; // 843

    let mut open_budget = task_budget(&[]).expect("default task budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(war_bytes), &mut open_budget)
        .expect("open nested WAR");
    let tree_scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".to_owned()),
    };

    // 1. `Engine::list_class_declarations` over `ArtifactTree` (no FactsCache, default task_budget)
    let mut list_budget = task_budget(&[]).expect("default task budget");
    let listing = engine
        .list_class_declarations(&snapshot, &tree_scope, &mut list_budget)
        .expect("WAR list_class_declarations");
    assert!(
        matches!(listing.execution, ExecutionReport::Complete { .. }),
        "expected Complete WAR listing, got {:?}",
        listing.execution
    );
    assert_eq!(listing.items.len(), 1 + 210 + 421);
    assert!(listing.unconfirmed.is_empty());
    // Phase 1 parses root (212) + all nested jars (631) = 843; Phase 2 opens each nested jar once
    // from root handle without rescanning root (+631) = 1474 <= 2 * total_entries.
    assert_eq!(
        list_budget.usage().archive_entries,
        total_entries + nested_entries,
        "WAR list_class_declarations must stay strictly linear (at most 2x nested entries, 1x root)"
    );

    // 2. `Engine::query` over `ArtifactTree` on BOTH `Walked` (non-resource) and `Entries`
    //    (resource-enabled) stream paths.
    let target_method = SymbolRef::Method {
        owner: JvmBytes(b"p/Target".to_vec()),
        name: JvmBytes(b"ping".to_vec()),
        descriptor: JvmBytes(b"()V".to_vec()),
    };
    for (label, consumers) in [
        (
            "non-resource WalkedScope",
            ConsumerSchema::new(
                1,
                [
                    ConsumerKind::Invocation,
                    ConsumerKind::Field,
                    ConsumerKind::Type,
                    ConsumerKind::Bootstrap,
                ],
            ),
        ),
        (
            "resource-enabled EntryScope",
            ConsumerSchema::new(
                1,
                [
                    ConsumerKind::Invocation,
                    ConsumerKind::Field,
                    ConsumerKind::Type,
                    ConsumerKind::Bootstrap,
                    ConsumerKind::Resource,
                ],
            ),
        ),
    ] {
        let mut q_budget = task_budget(&[]).expect("default task budget");
        let q_req = QueryRequest {
            relation: QueryRelation::MentionsSymbol,
            target: QueryTarget::Symbol {
                value: target_method.clone(),
            },
            physical: PhysicalView {
                snapshot: snapshot.id().clone(),
                scope: tree_scope.clone(),
            },
            consumers,
            max_items: 0,
            cursor: None,
        };
        let q_report = engine
            .query(&snapshot, &q_req, &mut q_budget)
            .expect("WAR query");
        assert!(
            matches!(q_report.execution, ExecutionReport::Complete { .. }),
            "{label}: expected Complete WAR query, got {:?}",
            q_report.execution
        );
        assert_eq!(
            q_report.coverage.dimensions.artifact_structural.state,
            CoverageState::CompleteWithinSchema,
            "{label}: expected CompleteWithinSchema"
        );
        assert_eq!(q_report.items.len(), 1, "{label}: expected 1 call item");
        assert_eq!(
            q_budget.usage().archive_entries,
            total_entries,
            "{label}: WAR Engine::query must charge exact 1x total directory entries across all containers"
        );
    }
}

#[test]
fn explicit_direct_mode_preserves_standalone_accounting_and_matches_walked_linear_results() {
    let engine = Engine::new();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..29 {
        let name = format!("p/Pad{i:02}");
        entries.push((format!("{name}.class"), minimal_class(name.as_bytes())));
    }
    entries.push((
        "p/Caller.class".to_owned(),
        caller_class(b"p/Caller", b"p/Target"),
    ));
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let mut open_b = task_budget(&[]).expect("budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(zip_entries(&refs)), &mut open_b)
        .expect("open jar");

    let req = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes(b"p/Target".to_vec()),
                name: JvmBytes(b"ping".to_vec()),
                descriptor: JvmBytes(b"()V".to_vec()),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema::new(1, [ConsumerKind::Invocation, ConsumerKind::Bootstrap]),
        max_items: 0,
        cursor: None,
    };

    let mut linear_b = task_budget(&[]).expect("budget");
    let linear = engine
        .query(&snapshot, &req, &mut linear_b)
        .expect("WalkedLinear query");

    let mut direct_b = task_budget(&[]).expect("budget");
    let direct = jarde_query::query::execute_with_read_mode(
        &snapshot,
        &req,
        EntryReadMode::Direct,
        &mut direct_b,
    )
    .expect("explicit Direct query");

    assert_eq!(linear.items, direct.items);
    assert_eq!(linear.coverage, direct.coverage);
    assert_eq!(linear.diagnostics, direct.diagnostics);
    assert_eq!(linear_b.usage().archive_entries, 30);
    // Explicit Direct rescans 0..=ordinal for each class across both Code and Bootstrap.
    assert_eq!(direct_b.usage().archive_entries, 30 + 2 * (30 * 31 / 2));
}

#[test]
fn damaged_nested_jar_prefix_falls_back_cleanly_in_list_class_declarations() {
    let engine = Engine::new();
    let c0 = minimal_class(b"p/Good0");
    let c1 = minimal_class(b"p/Good1");
    let c2 = minimal_class(b"p/Bad2");
    let mut nested_jar = zip_entries(&[
        ("p/Good0.class", &c0),
        ("p/Good1.class", &c1),
        ("p/Bad2.class", &c2),
    ]);
    // Corrupt the 3rd entry's central-directory local-header signature mismatch by altering the
    // 3rd local header's filename byte after the central directory has been built, leaving the
    // first two entries (`p/Good0.class`, `p/Good1.class`) undamaged in the enumerated prefix.
    let needle = b"p/Bad2.class";
    let first_occurrence = nested_jar
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("find local header name");
    nested_jar[first_occurrence] = b'q';

    let war_bytes = zip_entries(&[
        ("WEB-INF/classes/p/Root.class", &minimal_class(b"p/Root")),
        ("WEB-INF/lib/damaged.jar", &nested_jar),
    ]);
    let mut open_b = task_budget(&[]).expect("budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(war_bytes), &mut open_b)
        .expect("open war");
    let tree_scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".to_owned()),
    };

    let mut list_b = task_budget(&[]).expect("budget");
    let listing = engine
        .list_class_declarations(&snapshot, &tree_scope, &mut list_b)
        .expect("list_class_declarations on damaged nested jar");
    assert!(
        !matches!(listing.execution, ExecutionReport::Complete { .. }),
        "damaged nested jar must not report Complete"
    );
    let names: Vec<Vec<u8>> = listing
        .items
        .iter()
        .map(|item| item.declaration.this_class.raw().0.clone())
        .collect();
    assert_eq!(
        names,
        vec![b"p/Root".to_vec(), b"p/Good0".to_vec(), b"p/Good1".to_vec()],
        "undamaged prefix entries from damaged nested jar must still be confirmed via fallback"
    );
}
