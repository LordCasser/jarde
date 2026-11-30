use super::*;
use jarde_reader::view::MultiReleasePolicy;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const SPECIAL: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/SpecialProbe.class");
const BASE: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/BaseProbe.class");
const DEFAULT: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/DefaultProbe.class");
const LEFT_DEFAULT: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-special-dispatch/interface-super-proof/proof/LeftDefault.class"
);
const RIGHT_DEFAULT: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-special-dispatch/interface-super-proof/proof/RightDefault.class"
);
const BOTH_DEFAULT: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-special-dispatch/interface-super-proof/proof/BothDefault.class"
);

fn budget() -> Budget {
    let mut limits = crate::facade::task_limits(&[]).expect("default task limits");
    limits.input_bytes = u64::MAX;
    limits.archive_entries = u64::MAX;
    limits.entry_bytes = u64::MAX;
    limits.read_bytes = u64::MAX;
    limits.class_bytes = u64::MAX;
    limits.attribute_bytes = u64::MAX;
    limits.code_bytes = u64::MAX;
    limits.class_headers = u64::MAX;
    limits.method_bodies = u64::MAX;
    limits.ir_items = u64::MAX;
    limits.ir_edges = u64::MAX;
    limits.analysis_steps = u64::MAX;
    limits.normalization_clones = u64::MAX;
    limits.elapsed_millis = u64::MAX;
    Budget::new(limits)
}

fn jar(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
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

fn open(bytes: Vec<u8>) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes), &mut budget())
        .unwrap()
}

fn default_call_request(snapshot: &ArtifactSnapshot) -> crate::ir::MethodAnalysisRequest {
    let request = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let owner = Engine::new()
        .list_class_declarations(snapshot, &request.scope, &mut budget())
        .unwrap()
        .items
        .into_iter()
        .find(|class| class.declaration.this_class.raw().0 == b"SpecialProbe")
        .unwrap()
        .definition;
    crate::ir::MethodAnalysisRequest {
        environment: request.build(slice::from_ref(snapshot)).unwrap(),
        method: PhysicalMethodId {
            owner,
            name: JvmBytes(b"defaultCall".to_vec()),
            descriptor: JvmBytes(b"()I".to_vec()),
        },
        stages: MethodOperation::Recovery.stages().to_vec(),
    }
}

fn add_direct_interface(class: &[u8], interface: &[u8]) -> Vec<u8> {
    let pool = class_constant_pool(class, &budget()).unwrap();
    let last = &pool.last().unwrap().span;
    let pool_end = usize::try_from(last.start + last.length).unwrap();
    let pool_count = u16::from_be_bytes(class[8..10].try_into().unwrap());
    let interfaces_count = pool_end + 6;
    assert_eq!(&class[interfaces_count..interfaces_count + 2], &[0, 0]);

    let mut bytes = class[..8].to_vec();
    bytes.extend_from_slice(&(pool_count + 2).to_be_bytes());
    bytes.extend_from_slice(&class[10..pool_end]);
    bytes.push(1); // CONSTANT_Utf8
    bytes.extend_from_slice(&u16::try_from(interface.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(interface);
    bytes.push(7); // CONSTANT_Class
    bytes.extend_from_slice(&pool_count.to_be_bytes());
    bytes.extend_from_slice(&class[pool_end..interfaces_count]);
    bytes.extend_from_slice(&1_u16.to_be_bytes());
    bytes.extend_from_slice(&(pool_count + 1).to_be_bytes());
    bytes.extend_from_slice(&class[interfaces_count + 2..]);
    bytes
}

fn replace_pool_utf8(bytes: &mut Vec<u8>, from: &[u8], to: &[u8]) {
    let pool = class_constant_pool(bytes, &budget()).unwrap();
    let entry = pool
        .iter()
        .find(|entry| matches!(&entry.kind, CpEntryKind::Utf8 { bytes } if bytes.0 == from))
        .unwrap();
    let start = usize::try_from(entry.span.start).unwrap();
    let end = start + usize::try_from(entry.span.length).unwrap();
    let length = u16::try_from(to.len()).unwrap().to_be_bytes();
    bytes.splice(start + 1..end, length.into_iter().chain(to.iter().copied()));
}

fn recover(snapshot: &ArtifactSnapshot) -> RecoveredMethod {
    Engine::new()
        .recover_method(
            slice::from_ref(snapshot),
            crate::SourceTarget::JAVA_8,
            &default_call_request(snapshot),
            &mut budget(),
        )
        .unwrap()
}

#[test]
fn interface_hierarchy_cycles_are_unknown() {
    let cyclic = add_direct_interface(DEFAULT, b"DefaultProbe");
    let snapshot = open(jar(&[
        (b"SpecialProbe.class", SPECIAL),
        (b"BaseProbe.class", BASE),
        (b"DefaultProbe.class", &cyclic),
    ]));
    let recovered = recover(&snapshot);
    let report = recovered.recovery();
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(report.text.contains("no selected proof"), "{}", report.text);
}

#[test]
fn interface_hierarchy_observes_depth_when_reusing_a_completed_path() {
    let base = add_direct_interface(BASE, b"DefaultProbe");
    let default = add_direct_interface(DEFAULT, b"LeftDefault");
    let mut left = LEFT_DEFAULT.to_vec();
    replace_pool_utf8(&mut left, b"proof/LeftDefault", b"LeftDefault");
    let snapshot = open(jar(&[
        (b"SpecialProbe.class", SPECIAL),
        (b"BaseProbe.class", &base),
        (b"DefaultProbe.class", &default),
        (b"LeftDefault.class", &left),
    ]));
    let request = default_call_request(&snapshot);
    // At limit 1, the qualifier's path completes from depth 0. The superclass then reuses it
    // from depth 1, so the qualifier's saved height must still trigger the stop.
    for depth in [0, 1] {
        let mut limits = budget().limits().clone();
        limits.dependency_depth = depth;
        let recovered = Engine::new()
            .recover_method(
                slice::from_ref(&snapshot),
                crate::SourceTarget::JAVA_8,
                &request,
                &mut Budget::new(limits),
            )
            .unwrap();
        assert!(matches!(
            recovered.recovery().outcome,
            jarde_java::RecoveryOutcome::Stopped(StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::DependencyDepth,
                limit,
                consumed,
                requested: 1,
                ..
            }) if limit == depth && consumed == depth
        ));
    }
}

#[test]
fn unique_source_default_rejects_multiple_inherited_defaults() {
    let mut overriding = BOTH_DEFAULT.to_vec();
    let mut left = LEFT_DEFAULT.to_vec();
    let mut right = RIGHT_DEFAULT.to_vec();
    replace_pool_utf8(&mut overriding, b"proof/BothDefault", b"DefaultProbe");
    replace_pool_utf8(&mut overriding, b"proof/LeftDefault", b"LeftDefault");
    replace_pool_utf8(&mut overriding, b"proof/RightDefault", b"RightDefault");
    replace_pool_utf8(&mut left, b"proof/LeftDefault", b"LeftDefault");
    replace_pool_utf8(&mut right, b"proof/RightDefault", b"RightDefault");
    let mut conflicting = overriding.clone();
    replace_pool_utf8(&mut conflicting, b"value", b"other");
    for (interface, expect_proof) in [(&overriding, true), (&conflicting, false)] {
        let snapshot = open(jar(&[
            (b"SpecialProbe.class", SPECIAL),
            (b"BaseProbe.class", BASE),
            (b"DefaultProbe.class", interface),
            (b"LeftDefault.class", &left),
            (b"RightDefault.class", &right),
        ]));
        let recovered = recover(&snapshot);
        let report = recovered.recovery();
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
        assert_eq!(
            report.text.contains("DefaultProbe.super.value()"),
            expect_proof,
            "{}",
            report.text
        );
        assert_eq!(report.text.contains("no selected proof"), !expect_proof);
    }
}

#[test]
fn interface_super_reselects_same_physical_interface_in_the_defining_loader() {
    let caller = open(jar(&[(b"SpecialProbe.class", SPECIAL)]));
    let base = add_direct_interface(BASE, b"DefaultProbe");
    let base = open(jar(&[(b"BaseProbe.class", &base)]));
    let default = open(jar(&[(b"DefaultProbe.class", DEFAULT)]));
    let root = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId(ROOT_CONTAINER.into()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let mut request = default_call_request(&caller);
    let mut app = request.environment.runtime.load_domain.clone();
    let parent = LoadDomain {
        loader: LoaderId("parent".into()),
        roots: vec![root(&base), root(&default)],
        ..app.clone()
    };
    app.parent_loader = Some(parent.loader.clone());
    app.roots.push(root(&default));
    let default_snapshot = default.id().clone();
    let content = [caller, base, default];

    // BaseProbe implements the parent loader's interface. Only parent-first delegation
    // makes the caller select that same runtime class, making the qualifier redundant.
    for (delegation, expect_proof, expected_loaders) in [
        (
            DelegationPolicy::ChildFirst,
            true,
            ["app", "parent"].as_slice(),
        ),
        (DelegationPolicy::ParentFirst, false, ["parent"].as_slice()),
    ] {
        app.delegation = delegation;
        request.environment.runtime.load_domain = app.clone();
        request.environment.domains = vec![app.clone(), parent.clone()];
        let recovered = Engine::new()
            .recover_method(
                &content,
                crate::SourceTarget::JAVA_8,
                &request,
                &mut budget(),
            )
            .unwrap();
        let report = recovered.recovery();
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
        assert_eq!(
            report.text.contains("DefaultProbe.super.value()"),
            expect_proof,
            "{:?}: {}",
            app.delegation,
            report.text
        );
        assert_eq!(report.text.contains("no selected proof"), !expect_proof);
        let inputs: Vec<_> = report
            .artifact
            .binding()
            .unwrap()
            .dependencies()
            .iter()
            .filter(|input| input.definition.snapshot() == &default_snapshot)
            .collect();
        assert_eq!(inputs.len(), expected_loaders.len());
        for loader in expected_loaders {
            assert!(inputs.iter().any(|input| input.loader.0 == *loader));
        }
        assert!(
            inputs
                .iter()
                .all(|input| input.definition == inputs[0].definition)
        );
    }
}
