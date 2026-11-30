//! Nested-family, member-inner, and Outer.super bridge proof tests (migrated from src/member_inner.rs).

use jarde::*;
use jarde_java::class_unit::channels::nested_family::*;
use jarde_java::class_unit::model::{
    ClassSourceAssemblyContext, read_class_source_assembly_context,
};
use jarde_reader::budget::{CancellationToken, Limits};
use jarde_reader::classfile::{
    ClassMemberFacts, CpEntryKind, ResolvedInnerClass, class_constant_pool, class_member_facts,
};
use jarde_reader::error::Error;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Read, Write};

const FAMILY_VISIBILITY_FLAGS: u16 = 0x0001 | 0x0002 | 0x0004;

const INNER: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/classes/nested/SimpleOuter$Inner.class"
);
const OWNER: &str = "nested/SimpleOuter$Inner";
const DESCRIPTOR: &str = "(Lnested/SimpleOuter;I)V";
const GENERIC_JAR: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/non-generic-outer-generic-member/original-outer-g-none.jar"
);
const GENERIC_OWNER: &str = "minimal/Outer$Inner";
const GENERIC_DESCRIPTOR: &str = "(Lminimal/Outer;Ljava/lang/Object;)V";
const FAMILY_JAR: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/named-member-family-stage1/fixture.jar"
);
const OUTER_SUPER_JAR: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/named-member-outer-receiver/variants/fixture.jar"
);

fn archive_class_bytes(archive_bytes: &[u8], path: &[u8]) -> Vec<u8> {
    let archive = rawzip::ZipArchive::from_slice(archive_bytes).unwrap();
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().unwrap() {
        if header.file_path().as_ref() == path {
            let entry = archive.get_entry(header.wayfinder()).unwrap();
            let decoder = flate2::bufread::DeflateDecoder::new(entry.data());
            let mut reader = entry.verifying_reader(decoder);
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).unwrap();
            return bytes;
        }
    }
    panic!("frozen archive contains requested class")
}

fn effectful_bridge_jar() -> Vec<u8> {
    let entries: &[(&[u8], &[u8])] = &[
        (
            b"EffectsBase.class",
            include_bytes!(
                "fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/EffectsBase.class"
            ),
        ),
        (
            b"OuterSuperEffects.class",
            include_bytes!(
                "fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects.class"
            ),
        ),
        (
            b"OuterSuperEffects$Member.class",
            include_bytes!(
                "fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects$Member.class"
            ),
        ),
    ];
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

fn family_bytes(path: &[u8]) -> Vec<u8> {
    let archive = rawzip::ZipArchive::from_slice(FAMILY_JAR).unwrap();
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().unwrap() {
        if header.file_path().as_ref() == path {
            let entry = archive.get_entry(header.wayfinder()).unwrap();
            let decoder = flate2::bufread::DeflateDecoder::new(entry.data());
            let mut reader = entry.verifying_reader(decoder);
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).unwrap();
            return bytes;
        }
    }
    panic!("frozen family jar contains requested class")
}

fn family_facts(
    bytes: &[u8],
    budget: &mut Budget,
) -> (
    ClassMemberFacts,
    Vec<CpEntryFacts>,
    ClassSourceAssemblyContext,
) {
    let facts = class_member_facts(bytes, budget).unwrap();
    let pool = class_constant_pool(bytes, budget).unwrap();
    let shells: Vec<_> = facts
        .attributes
        .iter()
        .filter(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"InnerClasses" | b"EnclosingMethod"
            )
        })
        .cloned()
        .collect();
    let nesting = read_class_source_assembly_context(bytes, &shells, &pool, budget).unwrap();
    (facts, pool, nesting)
}

#[test]
fn outer_super_bridge_and_call_require_exact_body_target_and_capture_value() {
    let engine = Engine::new();
    let mut budget = budget();
    let snapshot = engine
        .open(ArtifactInput::bytes(OUTER_SUPER_JAR.to_vec()), &mut budget)
        .unwrap();
    let environment = EnvironmentRequest {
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
    let root = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("OuterReceiverCases"),
                },
                environment: environment.clone(),
            },
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("frozen Outer must resolve: {other:?}"),
    };
    let child = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("OuterReceiverCases$Member"),
                },
                environment: environment.clone(),
            },
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("frozen Member must resolve: {other:?}"),
    };
    let parent = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("ReceiverBase"),
                },
                environment: environment.clone(),
            },
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("frozen direct superclass must resolve: {other:?}"),
    };
    let selected = environment.build(std::slice::from_ref(&snapshot)).unwrap();
    let outer_bytes = archive_class_bytes(OUTER_SUPER_JAR, b"OuterReceiverCases.class");
    let parent_bytes = archive_class_bytes(OUTER_SUPER_JAR, b"ReceiverBase.class");
    let child_bytes = archive_class_bytes(OUTER_SUPER_JAR, b"OuterReceiverCases$Member.class");
    let outer_facts = class_member_facts(&outer_bytes, &mut budget).unwrap();
    let parent_facts = class_member_facts(&parent_bytes, &mut budget).unwrap();
    let child_facts = class_member_facts(&child_bytes, &mut budget).unwrap();
    let bridge_id = root
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"access$101")
        .unwrap()
        .item
        .identity
        .clone();
    let bridge_analysis = jarde_jvm::analyze_method_ir(
        std::slice::from_ref(&snapshot),
        &jarde::ir::MethodAnalysisRequest {
            environment: selected.clone(),
            method: bridge_id.clone(),
            stages: MethodOperation::Analysis.stages().to_vec(),
        },
        &mut budget,
    )
    .unwrap();
    let bridge = prove_outer_super_bridge(
        &outer_facts,
        &parent_facts,
        &parent.class,
        &bridge_id,
        bridge_analysis.ir(),
        &mut budget,
    )
    .unwrap()
    .unwrap();
    assert_eq!(bridge.invoke_bci, 1);
    assert_eq!(bridge.target_owner.0, b"ReceiverBase");
    assert_eq!(bridge.target_name.0, b"value");
    assert_eq!(bridge.target_descriptor.0, b"()I");
    assert_eq!(bridge.target_method.owner, parent.class);
    assert_eq!(bridge.target_method.name, bridge.target_name);
    assert_eq!(bridge.target_method.descriptor, bridge.target_descriptor);

    let mut wrong_parent = parent_facts.clone();
    wrong_parent.this_class = outer_facts.this_class.clone();
    assert!(
        prove_outer_super_bridge(
            &outer_facts,
            &wrong_parent,
            &parent.class,
            &bridge_id,
            bridge_analysis.ir(),
            &mut budget,
        )
        .unwrap()
        .is_err()
    );
    let mut wrong_target = parent_facts.clone();
    wrong_target
        .methods
        .iter_mut()
        .find(|method| method.name.raw().0 == b"value")
        .unwrap()
        .access_flags |= 0x0008;
    assert!(
        prove_outer_super_bridge(
            &outer_facts,
            &wrong_target,
            &parent.class,
            &bridge_id,
            bridge_analysis.ir(),
            &mut budget,
        )
        .unwrap()
        .is_err()
    );
    let mut extra_effect = bridge_analysis.ir().code().unwrap().clone();
    extra_effect
        .instructions
        .insert(1, extra_effect.instructions[0].clone());
    assert!(
        prove_outer_super_bridge_body(
            &outer_facts,
            &parent_facts,
            &parent.class,
            &bridge_id,
            bridge_analysis.ir(),
            &extra_effect,
            &mut budget,
        )
        .unwrap()
        .is_err()
    );

    let analyses: Vec<_> = child_facts
        .methods
        .iter()
        .map(|method| {
            let id = PhysicalMethodId {
                owner: child.class.clone(),
                name: method.name.raw().clone(),
                descriptor: method.descriptor.raw().clone(),
            };
            let analysis = jarde_jvm::analyze_method_ir(
                std::slice::from_ref(&snapshot),
                &jarde::ir::MethodAnalysisRequest {
                    environment: selected.clone(),
                    method: id.clone(),
                    stages: MethodOperation::Analysis.stages().to_vec(),
                },
                &mut budget,
            )
            .unwrap();
            (id, analysis)
        })
        .collect();
    let irs: Vec<_> = analyses
        .iter()
        .map(|(id, analysis)| (id.clone(), analysis.ir()))
        .collect();
    let capture = prove_family_capture(b"OuterReceiverCases", &child_facts, &irs, &mut budget)
        .unwrap()
        .unwrap();
    let (caller, compare) = analyses
        .iter()
        .find(|(id, _)| id.name.0 == b"compare")
        .unwrap();
    let call = prove_outer_super_call(caller, compare.ir(), &capture, &bridge, 38, &mut budget)
        .unwrap()
        .unwrap();
    assert_eq!((call.capture_read_bci, call.call_bci), (35, 38));
    assert!(call.argument_bcis.is_empty());

    // `access$000(other)` has the same Outer parameter descriptor, but its SSA value is
    // aload_1 rather than the captured field. A proof-unit symbolic substitution isolates
    // that distinction from the different helper name.
    let mut same_type_other = bridge.clone();
    same_type_other.bridge.name = JvmBytes(b"access$000".to_vec());
    let refusal = prove_outer_super_call(
        caller,
        compare.ir(),
        &capture,
        &same_type_other,
        8,
        &mut budget,
    )
    .unwrap()
    .unwrap_err();
    assert!(refusal.contains("capture"), "{refusal}");
    assert!(
        prove_outer_super_call(caller, compare.ir(), &capture, &bridge, 50, &mut budget)
            .unwrap()
            .is_err()
    ); // Member's own invokevirtual value()
}

#[test]
fn outer_super_call_keeps_effectful_arguments_in_physical_order() {
    let jar = effectful_bridge_jar();
    let engine = Engine::new();
    let mut budget = budget();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.clone()), &mut budget)
        .unwrap();
    let environment = EnvironmentRequest {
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
    let selected = environment.build(std::slice::from_ref(&snapshot)).unwrap();
    let report_for = |name: &str, budget: &mut Budget| match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(name),
                },
                environment: environment.clone(),
            },
            budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("effect fixture class must resolve: {other:?}"),
    };
    let root = report_for("OuterSuperEffects", &mut budget);
    let child = report_for("OuterSuperEffects$Member", &mut budget);
    let parent = report_for("EffectsBase", &mut budget);
    let outer_facts = class_member_facts(include_bytes!("fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects.class"), &mut budget).unwrap();
    let parent_facts = class_member_facts(include_bytes!("fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/EffectsBase.class"), &mut budget).unwrap();
    let child_facts = class_member_facts(include_bytes!("fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects$Member.class"), &mut budget).unwrap();
    let bridge_id = root
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"access$001")
        .unwrap()
        .item
        .identity
        .clone();
    let bridge_analysis = jarde_jvm::analyze_method_ir(
        std::slice::from_ref(&snapshot),
        &jarde::ir::MethodAnalysisRequest {
            environment: selected.clone(),
            method: bridge_id.clone(),
            stages: MethodOperation::Analysis.stages().to_vec(),
        },
        &mut budget,
    )
    .unwrap();
    let bridge = prove_outer_super_bridge(
        &outer_facts,
        &parent_facts,
        &parent.class,
        &bridge_id,
        bridge_analysis.ir(),
        &mut budget,
    )
    .unwrap()
    .unwrap();
    assert_eq!(bridge.target_descriptor.0, b"(II)I");
    assert_eq!(bridge.invoke_bci, 3);
    let analyses: Vec<_> = child_facts
        .methods
        .iter()
        .map(|method| {
            let id = PhysicalMethodId {
                owner: child.class.clone(),
                name: method.name.raw().clone(),
                descriptor: method.descriptor.raw().clone(),
            };
            let analysis = jarde_jvm::analyze_method_ir(
                std::slice::from_ref(&snapshot),
                &jarde::ir::MethodAnalysisRequest {
                    environment: selected.clone(),
                    method: id.clone(),
                    stages: MethodOperation::Analysis.stages().to_vec(),
                },
                &mut budget,
            )
            .unwrap();
            (id, analysis)
        })
        .collect();
    let irs: Vec<_> = analyses
        .iter()
        .map(|(id, analysis)| (id.clone(), analysis.ir()))
        .collect();
    let capture = prove_family_capture(b"OuterSuperEffects", &child_facts, &irs, &mut budget)
        .unwrap()
        .unwrap();
    let (caller, run) = analyses.iter().find(|(id, _)| id.name.0 == b"run").unwrap();
    let proof = prove_outer_super_call(caller, run.ir(), &capture, &bridge, 14, &mut budget)
        .unwrap()
        .unwrap();
    assert_eq!(proof.capture_read_bci, 1);
    assert_eq!(proof.argument_bcis, vec![6, 11]);
}

#[test]
fn family_capture_distinguishes_other_and_refuses_unclosed_shapes() {
    let engine = Engine::new();
    let mut budget = budget();
    let snapshot = engine
        .open(ArtifactInput::bytes(FAMILY_JAR.to_vec()), &mut budget)
        .unwrap();
    let environment = EnvironmentRequest {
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
    let report = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("NamedMemberFamilyStage1"),
                },
                environment: environment.clone(),
            },
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unique frozen family: {other:?}"),
    };
    let ClassSourceMemberFamily::Prepared { child, .. } = &report.member_family else {
        panic!("frozen family relation must prepare")
    };
    let child_bytes = family_bytes(b"NamedMemberFamilyStage1$Member.class");
    let (facts, _, _) = family_facts(&child_bytes, &mut budget);
    let selected = environment.build(std::slice::from_ref(&snapshot)).unwrap();
    let analyses: Vec<_> = facts
        .methods
        .iter()
        .filter(|method| {
            method
                .attributes
                .iter()
                .any(|attribute| attribute.name.raw().0 == b"Code")
        })
        .map(|method| {
            let id = PhysicalMethodId {
                owner: child.class.clone(),
                name: method.name.raw().clone(),
                descriptor: method.descriptor.raw().clone(),
            };
            let analysis = jarde_jvm::analyze_method_ir(
                std::slice::from_ref(&snapshot),
                &jarde::ir::MethodAnalysisRequest {
                    environment: selected.clone(),
                    method: id.clone(),
                    stages: MethodOperation::Analysis.stages().to_vec(),
                },
                &mut budget,
            )
            .unwrap();
            (id, analysis)
        })
        .collect();
    let irs: Vec<_> = analyses
        .iter()
        .map(|(id, analysis)| (id.clone(), analysis.ir()))
        .collect();
    let proved = prove_family_capture(b"NamedMemberFamilyStage1", &facts, &irs, &mut budget)
        .unwrap()
        .unwrap();
    assert_eq!(proved.reads.len(), 1);
    assert_eq!(proved.reads[0].bci, 8);
    assert_eq!(proved.reads[0].consumer_bcis, vec![11]);

    let mut duplicate_field = facts.clone();
    duplicate_field
        .fields
        .push(duplicate_field.fields[0].clone());
    duplicate_field.field_count += 1;
    assert!(
        prove_family_capture(
            b"NamedMemberFamilyStage1",
            &duplicate_field,
            &irs,
            &mut budget
        )
        .unwrap()
        .is_err()
    );
    let mut nonfinal_field = facts.clone();
    nonfinal_field.fields[0].access_flags &= !0x0010;
    assert!(
        prove_family_capture(
            b"NamedMemberFamilyStage1",
            &nonfinal_field,
            &irs,
            &mut budget
        )
        .unwrap()
        .is_err()
    );
    let mut duplicate_constructor = facts.clone();
    duplicate_constructor
        .methods
        .push(duplicate_constructor.methods[0].clone());
    duplicate_constructor.method_count += 1;
    assert!(
        prove_family_capture(
            b"NamedMemberFamilyStage1",
            &duplicate_constructor,
            &irs,
            &mut budget
        )
        .unwrap()
        .is_err()
    );
}

#[test]
fn raw_member_relation_uses_mutf8_identity_for_supplementary_names() {
    let root = b"NamedMemberFamilyStage1";
    let root_bytes = family_bytes(b"NamedMemberFamilyStage1.class");
    let child_bytes = family_bytes(b"NamedMemberFamilyStage1$Member.class");
    let mut budget = budget();
    let (_, mut root_pool, mut root_nesting) = family_facts(&root_bytes, &mut budget);
    let (mut child, mut child_pool, mut child_nesting) = family_facts(&child_bytes, &mut budget);
    let inner = JvmBytes::from_unicode("𐐀Member");
    let binary = [root.as_slice(), b"$", inner.0.as_slice()].concat();
    for (pool, nesting) in [
        (&mut root_pool, &mut root_nesting),
        (&mut child_pool, &mut child_nesting),
    ] {
        for row in &mut nesting.inner_classes {
            row.inner_name = Some(inner.clone());
            let entry = pool
                .iter_mut()
                .find(|entry| entry.index == row.class_index)
                .unwrap();
            let CpEntryKind::Class { name, .. } = &mut entry.kind else {
                panic!("a class row")
            };
            *name = JvmBytes(binary.clone());
        }
    }
    child.this_class = jarde_reader::model::JvmString::from_mutf8(binary.clone()).unwrap();
    let FamilyRootScan::Candidate(candidate) =
        scan_family_root(root, &root_nesting, &root_pool, &mut budget).unwrap()
    else {
        panic!("scalar MUTF-8 member must be a candidate")
    };
    assert_eq!(candidate.child_name, binary);
    assert_eq!(candidate.simple_name, "𐐀Member");
    assert!(
        child_relation_agrees(
            root,
            &candidate,
            &child,
            &child_nesting,
            &child_pool,
            &mut budget
        )
        .unwrap()
    );
    // Standard UTF-8 bytes are not the raw InnerClasses identity, even for the same glyph.
    child_nesting.inner_classes[0].inner_name = Some(JvmBytes("𐐀Member".as_bytes().to_vec()));
    assert!(
        !child_relation_agrees(
            root,
            &candidate,
            &child,
            &child_nesting,
            &child_pool,
            &mut budget
        )
        .unwrap()
    );
    root_nesting.inner_classes[0].inner_name = Some(JvmBytes(b"\xed\xa0\x81".to_vec()));
    assert!(matches!(
        scan_family_root(root, &root_nesting, &root_pool, &mut budget).unwrap(),
        FamilyRootScan::Refused(_)
    ));
}

#[test]
fn family_relation_needs_matching_typed_rows_and_uses_member_flags() {
    let root_bytes = family_bytes(b"NamedMemberFamilyStage1.class");
    let child_bytes = family_bytes(b"NamedMemberFamilyStage1$Member.class");
    let mut budget = budget();
    let (_, root_pool, root_nesting) = family_facts(&root_bytes, &mut budget);
    let (child_facts, child_pool, child_nesting) = family_facts(&child_bytes, &mut budget);
    let FamilyRootScan::Candidate(candidate) = scan_family_root(
        b"NamedMemberFamilyStage1",
        &root_nesting,
        &root_pool,
        &mut budget,
    )
    .unwrap() else {
        panic!("root typed row names one child")
    };
    assert_eq!(candidate.simple_name, "Member");
    assert_eq!(candidate.access_flags & FAMILY_VISIBILITY_FLAGS, 0);
    assert_eq!(child_facts.access_flags & 0x0001, 0);
    assert!(
        child_relation_agrees(
            b"NamedMemberFamilyStage1",
            &candidate,
            &child_facts,
            &child_nesting,
            &child_pool,
            &mut budget,
        )
        .unwrap()
    );

    let mut no_root_row = root_nesting.clone();
    no_root_row.inner_classes.clear();
    assert_eq!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &no_root_row,
            &root_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Absent
    );
    let mut duplicate_root = root_nesting.clone();
    duplicate_root
        .inner_classes
        .push(root_nesting.inner_classes[0].clone());
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &duplicate_root,
            &root_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Refused(_)
    ));
    let mut static_only = root_nesting.clone();
    static_only.inner_classes[0].access_flags |= 0x0008;
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &static_only,
            &root_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Candidate(candidate) if candidate.access_flags & 0x0008 != 0
    ));
    let mut static_sibling = root_nesting.clone();
    let mut static_row = root_nesting.inner_classes[0].clone();
    static_row.access_flags |= 0x0008;
    static_sibling.inner_classes.push(static_row);
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &static_sibling,
            &root_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Refused(_)
    ));
    let mut sibling_pool = root_pool.clone();
    let mut sibling_class = sibling_pool
        .iter()
        .find(|entry| entry.index == root_nesting.inner_classes[0].class_index)
        .unwrap()
        .clone();
    sibling_class.index = sibling_pool.iter().map(|entry| entry.index).max().unwrap() + 1;
    let CpEntryKind::Class { name, .. } = &mut sibling_class.kind else {
        unreachable!("InnerClasses class index names a Class entry")
    };
    name.0 = b"NamedMemberFamilyStage1$Static".to_vec();
    let sibling_index = sibling_class.index;
    sibling_pool.push(sibling_class);
    static_sibling.inner_classes.last_mut().unwrap().class_index = sibling_index;
    static_sibling
        .inner_classes
        .last_mut()
        .unwrap()
        .inner_name
        .as_mut()
        .unwrap()
        .0 = b"Static".to_vec();
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &static_sibling,
            &sibling_pool,
            &mut budget,
        )
        .unwrap(),
        // The mixed family keeps both members: the non-static candidate stays the narrow
        // channel's selection while the static sibling takes the fold road beside it —
        // where this row set used to select the candidate alone and drop the static row.
        FamilyRootScan::StaticMembersWithInstance {
            statics,
            candidate: found,
        } if found == candidate
            && statics.len() == 1
            && statics[0].simple_name == "Static"
            && statics[0].access_flags & 0x0008 != 0
    ));
    let mut dollar_pool = root_pool.clone();
    let child_entry = dollar_pool
        .iter_mut()
        .find(|entry| entry.index == root_nesting.inner_classes[0].class_index)
        .unwrap();
    let CpEntryKind::Class { name, .. } = &mut child_entry.kind else {
        unreachable!("InnerClasses class index names a Class entry")
    };
    name.0 = b"NamedMemberFamilyStage1$$A".to_vec();
    let mut dollar_row = root_nesting.clone();
    dollar_row.inner_classes[0].inner_name = Some(jarde_reader::model::JvmBytes(b"$A".to_vec()));
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &dollar_row,
            &dollar_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Candidate(found) if found.simple_name == "$A"
    ));
    let root_class_index = root_pool
        .iter()
        .find_map(|entry| match &entry.kind {
            CpEntryKind::Class { name, .. } if name.0 == b"NamedMemberFamilyStage1" => {
                Some(entry.index)
            }
            _ => None,
        })
        .unwrap();
    let mut nested_root = root_nesting.clone();
    let mut self_row = root_nesting.inner_classes[0].clone();
    self_row.class_index = root_class_index;
    nested_root.inner_classes.push(self_row);
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &nested_root,
            &root_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Refused(_)
    ));

    let mut missing_child_row = child_nesting.clone();
    missing_child_row.inner_classes.clear();
    assert!(
        !child_relation_agrees(
            b"NamedMemberFamilyStage1",
            &candidate,
            &child_facts,
            &missing_child_row,
            &child_pool,
            &mut budget,
        )
        .unwrap()
    );
    let mut wrong_flags = child_nesting.clone();
    wrong_flags.inner_classes[0].access_flags |= 0x0001;
    assert!(
        !child_relation_agrees(
            b"NamedMemberFamilyStage1",
            &candidate,
            &child_facts,
            &wrong_flags,
            &child_pool,
            &mut budget,
        )
        .unwrap()
    );
    let mut local = child_nesting.clone();
    local.enclosing_method = Some(jarde_reader::classfile::EnclosingMethodFacts {
        class_index: 1,
        method_index: 1,
    });
    assert!(
        !child_relation_agrees(
            b"NamedMemberFamilyStage1",
            &candidate,
            &child_facts,
            &local,
            &child_pool,
            &mut budget,
        )
        .unwrap()
    );
}

#[test]
fn mixed_family_scan_collects_the_static_subset_beside_the_instance_candidate() {
    let root_bytes = family_bytes(b"NamedMemberFamilyStage1.class");
    let mut budget = budget();
    let (_, root_pool, root_nesting) = family_facts(&root_bytes, &mut budget);
    let member_row = root_nesting.inner_classes[0].clone();
    // One more named static sibling beside the root's own non-static member row, built the
    // way the relation test builds its `Static` sibling: a fresh Class entry and a row whose
    // name, owner and source spelling all agree.
    let add_static_sibling = |pool: &mut Vec<CpEntryFacts>,
                              nesting: &mut ClassSourceAssemblyContext,
                              simple: &[u8],
                              flags: u16| {
        let mut sibling = pool
            .iter()
            .find(|entry| entry.index == member_row.class_index)
            .unwrap()
            .clone();
        sibling.index = pool.iter().map(|entry| entry.index).max().unwrap() + 1;
        let CpEntryKind::Class { name, .. } = &mut sibling.kind else {
            unreachable!("InnerClasses class index names a Class entry")
        };
        name.0 = [b"NamedMemberFamilyStage1$", simple].concat();
        let class_index = sibling.index;
        pool.push(sibling);
        let mut row = member_row.clone();
        row.class_index = class_index;
        row.inner_name = Some(jarde_reader::model::JvmBytes(simple.to_vec()));
        row.access_flags = flags;
        nesting.inner_classes.push(row);
    };
    // The pure static pair keeps its own family arm: two static rows, no candidate.
    let mut pair_pool = root_pool.clone();
    let mut pair_nesting = root_nesting.clone();
    pair_nesting.inner_classes.clear();
    add_static_sibling(&mut pair_pool, &mut pair_nesting, b"One", 0x0008);
    add_static_sibling(&mut pair_pool, &mut pair_nesting, b"Two", 0x0008);
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &pair_nesting,
            &pair_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::StaticMembers(rows) if rows.len() == 2
    ));
    // The three-child mixed family — two static rows beside the non-static candidate — used
    // to refuse the whole scan ("multiple direct static member rows are outside the one-child
    // family subset"); the subset now folds beside the candidate instead of blocking it.
    let mut mixed_pool = root_pool.clone();
    let mut mixed_nesting = root_nesting.clone();
    add_static_sibling(&mut mixed_pool, &mut mixed_nesting, b"One", 0x0008);
    add_static_sibling(&mut mixed_pool, &mut mixed_nesting, b"Two", 0x0008);
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &mixed_nesting,
            &mixed_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::StaticMembersWithInstance {
            statics,
            candidate,
        } if statics.len() == 2
            && candidate.simple_name == "Member"
            && candidate.access_flags & 0x0008 == 0
    ));
    // A declaration-only static abstract member beside the non-static candidate used to
    // refuse the scan through the one-child gate; its fold road does not select through
    // `Candidate`, so the gate keeps guarding only the pure static single-child shape.
    let mut abstract_mixed_pool = root_pool.clone();
    let mut abstract_mixed_nesting = root_nesting.clone();
    add_static_sibling(
        &mut abstract_mixed_pool,
        &mut abstract_mixed_nesting,
        b"Base",
        0x0408,
    );
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &abstract_mixed_nesting,
            &abstract_mixed_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::StaticMembersWithInstance { statics, .. }
            if statics.len() == 1 && statics[0].access_flags & 0x0400 != 0
    ));
    // The gate itself stays for the pure static shape it still guards: one declaration-only
    // static abstract member beside a direct enum row (counted, never collected) refuses.
    let mut enum_beside_pool = root_pool.clone();
    let mut enum_beside_nesting = root_nesting.clone();
    enum_beside_nesting.inner_classes.clear();
    add_static_sibling(
        &mut enum_beside_pool,
        &mut enum_beside_nesting,
        b"Base",
        0x0408,
    );
    add_static_sibling(
        &mut enum_beside_pool,
        &mut enum_beside_nesting,
        b"Color",
        0x4019,
    );
    assert!(matches!(
        scan_family_root(
            b"NamedMemberFamilyStage1",
            &enum_beside_nesting,
            &enum_beside_pool,
            &mut budget,
        )
        .unwrap(),
        FamilyRootScan::Refused(reason) if reason.contains("declaration-only static abstract")
    ));
}

#[test]
fn nested_enum_root_scan_requires_exact_rows_and_never_guesses_dollar_names() {
    let row = ResolvedInnerClass {
        class: b"p/Outer$Inner".to_vec(),
        outer_class: Some(b"p/Outer".to_vec()),
        inner_name: Some(jarde_reader::model::JvmBytes(b"Inner".to_vec())),
        access_flags: 0x4019,
    };
    let context = |rows: Vec<ResolvedInnerClass>| ClassSourceAssemblyContext {
        major_version: Some(52),
        resolved_inner_classes: rows,
        ..ClassSourceAssemblyContext::default()
    };
    let mut limits = budget();
    assert!(matches!(
        scan_nested_enum_root(b"p/Outer", &context(vec![row.clone()]), &mut limits).unwrap(),
        FamilyRootScan::Candidate(candidate)
            if candidate.child_name == b"p/Outer$Inner" && candidate.simple_name == "Inner"
    ));
    assert_eq!(
        scan_nested_enum_root(b"p/Outer", &context(Vec::new()), &mut limits).unwrap(),
        FamilyRootScan::Absent
    );
    assert_eq!(
        scan_nested_enum_root(b"p/Outer$TopLevel", &context(Vec::new()), &mut limits).unwrap(),
        FamilyRootScan::Absent
    );
    assert!(matches!(
        scan_nested_enum_root(
            b"p/Outer",
            &context(vec![row.clone(), row.clone()]),
            &mut limits
        )
        .unwrap(),
        FamilyRootScan::Refused(_)
    ));
    let mut conflict = row.clone();
    conflict.access_flags ^= 0x0001;
    assert!(matches!(
        scan_nested_enum_root(b"p/Outer", &context(vec![row, conflict]), &mut limits).unwrap(),
        FamilyRootScan::Refused(_)
    ));
    let enum_row = ResolvedInnerClass {
        class: b"p/Outer$Conflict".to_vec(),
        outer_class: Some(b"p/Outer".to_vec()),
        inner_name: Some(jarde_reader::model::JvmBytes(b"Conflict".to_vec())),
        access_flags: 0x4019,
    };
    let mut non_enum_conflict = enum_row.clone();
    non_enum_conflict.access_flags &= !0x4000;
    assert!(matches!(
        scan_nested_enum_root(
            b"p/Outer",
            &context(vec![enum_row, non_enum_conflict]),
            &mut limits
        )
        .unwrap(),
        FamilyRootScan::Refused(_)
    ));
    let wrong_owner = ResolvedInnerClass {
        class: b"p/Elsewhere$Inner".to_vec(),
        outer_class: Some(b"p/Elsewhere".to_vec()),
        inner_name: Some(jarde_reader::model::JvmBytes(b"Inner".to_vec())),
        access_flags: 0x4019,
    };
    assert_eq!(
        scan_nested_enum_root(b"p/Outer", &context(vec![wrong_owner]), &mut limits).unwrap(),
        FamilyRootScan::Absent
    );
}

#[test]
fn nested_enum_root_scan_reports_budget_and_cancellation_stops() {
    let context = ClassSourceAssemblyContext {
        major_version: Some(52),
        resolved_inner_classes: vec![ResolvedInnerClass {
            class: b"p/Outer$Inner".to_vec(),
            outer_class: Some(b"p/Outer".to_vec()),
            inner_name: Some(jarde_reader::model::JvmBytes(b"Inner".to_vec())),
            access_flags: 0x4019,
        }],
        ..ClassSourceAssemblyContext::default()
    };
    let mut limited = Budget::new(Limits {
        analysis_steps: 0,
        ..Limits::default()
    });
    assert!(matches!(
        scan_nested_enum_root(b"p/Outer", &context, &mut limited),
        Err(Error::BudgetExceeded { .. })
    ));
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let mut cancelled = Budget::with_cancellation_token(Limits::default(), cancellation);
    assert!(matches!(
        scan_nested_enum_root(b"p/Outer", &context, &mut cancelled),
        Err(Error::Cancelled { .. })
    ));
}

#[test]
fn family_row_scan_observes_real_budget_and_cancellation() {
    let bytes = family_bytes(b"NamedMemberFamilyStage1.class");
    let mut setup = budget();
    let (_, pool, nesting) = family_facts(&bytes, &mut setup);
    let mut limited = Budget::new(Limits {
        analysis_steps: 0,
        ..Limits::default()
    });
    assert!(matches!(
        scan_family_root(b"NamedMemberFamilyStage1", &nesting, &pool, &mut limited),
        Err(Error::BudgetExceeded { .. })
    ));
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let mut cancelled = Budget::with_cancellation_token(Limits::default(), cancellation);
    assert!(matches!(
        scan_family_root(b"NamedMemberFamilyStage1", &nesting, &pool, &mut cancelled),
        Err(Error::Cancelled { .. })
    ));
}

fn budget() -> Budget {
    Budget::new(Limits {
        input_bytes: u64::MAX,
        archive_entries: u64::MAX,
        entry_bytes: u64::MAX,
        read_bytes: u64::MAX,
        class_bytes: u64::MAX,
        attribute_bytes: u64::MAX,
        code_bytes: u64::MAX,
        result_items: u64::MAX,
        output_bytes: u64::MAX,
        class_headers: u64::MAX,
        method_bodies: u64::MAX,
        ir_items: u64::MAX,
        ir_edges: u64::MAX,
        analysis_steps: u64::MAX,
        normalization_clones: u64::MAX,
        nested_depth: u64::MAX,
        dependency_depth: u64::MAX,
        elapsed_millis: u64::MAX,
    })
}

fn generic_inner_bytes() -> Vec<u8> {
    let archive = rawzip::ZipArchive::from_slice(GENERIC_JAR).expect("frozen jar parses");
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().expect("frozen jar directory parses") {
        if header.file_path().as_ref() == b"minimal/Outer$Inner.class" {
            let entry = archive
                .get_entry(header.wayfinder())
                .expect("frozen inner entry parses");
            let decoder = flate2::bufread::DeflateDecoder::new(entry.data());
            let mut reader = entry.verifying_reader(decoder);
            let mut bytes = Vec::new();
            reader
                .read_to_end(&mut bytes)
                .expect("frozen inner entry inflates and verifies");
            return bytes;
        }
    }
    panic!("frozen jar contains the selected Inner class")
}

fn replace_utf8(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let unlimited = budget();
    let pool = class_constant_pool(bytes, &unlimited).expect("constant pool reads");
    let entry = pool
        .iter()
        .find(|entry| matches!(&entry.kind, CpEntryKind::Utf8 { bytes } if bytes.0 == old))
        .expect("fixture contains signature text");
    let start = usize::try_from(entry.span.start).expect("span start fits usize");
    assert_eq!(bytes.get(start), Some(&1), "entry is CONSTANT_Utf8");
    let length_start = start + 1;
    let payload_start = start + 3;
    let payload_end = payload_start + old.len();
    let mut changed = bytes.to_vec();
    changed.splice(payload_start..payload_end, new.iter().copied());
    changed[length_start..payload_start]
        .copy_from_slice(&u16::try_from(new.len()).unwrap().to_be_bytes());
    changed
}

#[test]
fn exact_target_relation_field_and_prologue_are_required() {
    let mut budget = budget();
    let facts = class_member_facts(INNER, &mut budget).unwrap();
    let proof = prove_target(
        INNER,
        &facts,
        &JvmBytes::from_unicode(OWNER),
        &JvmBytes::from_unicode(DESCRIPTOR),
        &mut budget,
    )
    .unwrap()
    .expect("frozen Java 8 member target proves");
    assert_eq!(proof.outer.0, b"nested/SimpleOuter");
    assert_eq!(proof.simple_name, "Inner");
    assert_eq!(proof.capture_field, JvmBytes::from_unicode("this$0"));

    assert!(
        prove_target(
            INNER,
            &facts,
            &JvmBytes::from_unicode(OWNER),
            &JvmBytes::from_unicode("(Lnested/SimpleOuter;)V"),
            &mut budget
        )
        .unwrap()
        .is_none()
    );
    let mut no_capture = facts.clone();
    no_capture
        .fields
        .iter_mut()
        .find(|field| field.name.raw().0 == b"this$0")
        .unwrap()
        .access_flags &= !0x1000;
    assert!(
        prove_target(
            INNER,
            &no_capture,
            &JvmBytes::from_unicode(OWNER),
            &JvmBytes::from_unicode(DESCRIPTOR),
            &mut budget
        )
        .unwrap()
        .is_none()
    );
    let mut ambiguous_capture = facts.clone();
    let capture = ambiguous_capture
        .fields
        .iter()
        .find(|field| field.name.raw().0 == b"this$0")
        .unwrap()
        .clone();
    ambiguous_capture.fields.push(capture);
    assert!(
        prove_target(
            INNER,
            &ambiguous_capture,
            &JvmBytes::from_unicode(OWNER),
            &JvmBytes::from_unicode(DESCRIPTOR),
            &mut budget
        )
        .unwrap()
        .is_none()
    );

    let mut wrong_prologue = INNER.to_vec();
    let constructor = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>")
        .unwrap();
    let code = method_code_facts(INNER, constructor, &mut budget).unwrap();
    let first_parameter_load = usize::try_from(code.code_span.start).unwrap() + 1;
    wrong_prologue[first_parameter_load] = 0x2c; // aload_2, not the physical outer parameter
    assert!(
        prove_target(
            &wrong_prologue,
            &facts,
            &JvmBytes::from_unicode(OWNER),
            &JvmBytes::from_unicode(DESCRIPTOR),
            &mut budget
        )
        .unwrap()
        .is_none()
    );

    let mut wrong_relation = INNER.to_vec();
    let inner_shell = facts
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"InnerClasses")
        .unwrap();
    let outer_index = usize::try_from(inner_shell.content_span.start).unwrap() + 4;
    wrong_relation[outer_index..outer_index + 2].copy_from_slice(&0_u16.to_be_bytes());
    let wrong_facts = class_member_facts(&wrong_relation, &mut budget).unwrap();
    assert!(
        prove_target(
            &wrong_relation,
            &wrong_facts,
            &JvmBytes::from_unicode(OWNER),
            &JvmBytes::from_unicode(DESCRIPTOR),
            &mut budget
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn generic_member_signature_and_constructor_tail_are_proved() {
    let bytes = generic_inner_bytes();
    let mut budget = budget();
    let facts = class_member_facts(&bytes, &mut budget).unwrap();
    let proof = prove_target(
        &bytes,
        &facts,
        &JvmBytes::from_unicode(GENERIC_OWNER),
        &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
        &mut budget,
    )
    .unwrap()
    .expect("frozen generic member target proves");
    assert!(proof.generic_diamond);
    assert_eq!(proof.outer.0, b"minimal/Outer");
    assert_eq!(proof.simple_name, "Inner");

    let wrong_class_variable = replace_utf8(
        &bytes,
        b"<V:Ljava/lang/Object;>Ljava/lang/Object;",
        b"<T:Ljava/lang/Object;>Ljava/lang/Object;",
    );
    let wrong_class_facts = class_member_facts(&wrong_class_variable, &mut budget).unwrap();
    assert!(
        prove_target(
            &wrong_class_variable,
            &wrong_class_facts,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );

    for wrong_class_signature in [
        b"<V:Ljava/lang/Number;>Ljava/lang/Object;".as_slice(),
        b"<V:TT;>Ljava/lang/Object;".as_slice(),
    ] {
        let malformed_scope = replace_utf8(
            &bytes,
            b"<V:Ljava/lang/Object;>Ljava/lang/Object;",
            wrong_class_signature,
        );
        let malformed_facts = class_member_facts(&malformed_scope, &mut budget).unwrap();
        assert!(
            prove_target(
                &malformed_scope,
                &malformed_facts,
                &JvmBytes::from_unicode(GENERIC_OWNER),
                &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
                &mut budget,
            )
            .unwrap()
            .is_none()
        );
    }

    let wrong_constructor_erasure = replace_utf8(&bytes, b"(TV;)V", b"(Ljava/lang/String;)V");
    let wrong_constructor_facts =
        class_member_facts(&wrong_constructor_erasure, &mut budget).unwrap();
    assert!(
        prove_target(
            &wrong_constructor_erasure,
            &wrong_constructor_facts,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );

    let mut missing_class_signature = facts.clone();
    missing_class_signature
        .attributes
        .retain(|attribute| attribute.name.raw().0 != b"Signature");
    assert!(
        prove_target(
            &bytes,
            &missing_class_signature,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );

    let mut duplicate_class_signature = facts.clone();
    let signature_shell = duplicate_class_signature
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Signature")
        .unwrap()
        .clone();
    duplicate_class_signature.attributes.push(signature_shell);
    assert!(
        prove_target(
            &bytes,
            &duplicate_class_signature,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );

    let constructor_index = facts
        .methods
        .iter()
        .position(|method| method.name.raw().0 == b"<init>")
        .unwrap();
    let mut missing_constructor_signature = facts.clone();
    missing_constructor_signature.methods[constructor_index]
        .attributes
        .retain(|attribute| attribute.name.raw().0 != b"Signature");
    assert!(
        prove_target(
            &bytes,
            &missing_constructor_signature,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );

    let mut duplicate_constructor_signature = facts.clone();
    let constructor_signature_shell = duplicate_constructor_signature.methods[constructor_index]
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Signature")
        .unwrap()
        .clone();
    duplicate_constructor_signature.methods[constructor_index]
        .attributes
        .push(constructor_signature_shell);
    assert!(
        prove_target(
            &bytes,
            &duplicate_constructor_signature,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );

    let mut overloaded = facts.clone();
    overloaded
        .methods
        .push(overloaded.methods[constructor_index].clone());
    assert!(
        prove_target(
            &bytes,
            &overloaded,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut budget,
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn generic_signature_proof_preserves_budget_and_cancellation_stops() {
    let bytes = generic_inner_bytes();
    let mut setup_budget = budget();
    let facts = class_member_facts(&bytes, &mut setup_budget).unwrap();

    let mut limited = Budget::new(Limits {
        class_bytes: 0,
        ..Limits::default()
    });
    assert!(matches!(
        prove_target(
            &bytes,
            &facts,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut limited,
        ),
        Err(Error::BudgetExceeded { .. })
    ));

    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let mut cancelled = Budget::with_cancellation_token(
        Limits {
            class_bytes: u64::MAX,
            ..Limits::default()
        },
        cancellation,
    );
    assert!(matches!(
        prove_target(
            &bytes,
            &facts,
            &JvmBytes::from_unicode(GENERIC_OWNER),
            &JvmBytes::from_unicode(GENERIC_DESCRIPTOR),
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));

    let mut plain_budget = budget();
    let plain_facts = class_member_facts(INNER, &mut plain_budget).unwrap();
    let plain = prove_target(
        INNER,
        &plain_facts,
        &JvmBytes::from_unicode(OWNER),
        &JvmBytes::from_unicode(DESCRIPTOR),
        &mut plain_budget,
    )
    .unwrap()
    .expect("existing non-generic member proof remains available");
    assert!(!plain.generic_diamond);
}
