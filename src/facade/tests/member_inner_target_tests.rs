use super::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const FULL_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/invalid-controls/full-target.jar"
);
const MISSING_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/invalid-controls/missing-target.jar"
);
const WRONG_RELATION_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/invalid-controls/byte-variants/wrong-relation.jar"
);
const WRONG_OUTER_RELATION_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/invalid-controls/byte-variants/wrong-outer-relation.jar"
);
const OUTER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/classes/nested/SimpleOuter.class"
);
const INNER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/classes/nested/SimpleOuter$Inner.class"
);
const CALLER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/classes/nested/UseInner.class"
);
const RUNNER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/classes/nested/InnerRunner.class"
);
const MATRIX_OUTER: &[u8] = include_bytes!(
    "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/Outer.class"
);
const MATRIX_A: &[u8] = include_bytes!(
    "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/Outer$A.class"
);
const MATRIX_PLAIN: &[u8] = include_bytes!(
    "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/Outer$A$Plain.class"
);
const MATRIX_GENERIC: &[u8] = include_bytes!(
    "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/Outer$A$Generic.class"
);
const MATRIX_CALLERS: [(&str, &[u8]); 4] = [
    (
        "UsePlainRaw",
        include_bytes!(
            "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/UsePlainRaw.class"
        ),
    ),
    (
        "UsePlain",
        include_bytes!(
            "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/UsePlain.class"
        ),
    ),
    (
        "UseGenericObject",
        include_bytes!(
            "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/UseGenericObject.class"
        ),
    ),
    (
        "UseGenericTyped",
        include_bytes!(
            "../../../tests/fixtures/recover-generic-enclosing-member-call-sites/matrix/UseGenericTyped.class"
        ),
    ),
];

fn test_budget() -> Budget {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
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
    limits.result_items = u64::MAX;
    limits.elapsed_millis = u64::MAX;
    Budget::new(limits)
}

fn fixture(
    jar: &[u8],
) -> (
    ArtifactSnapshot,
    crate::ir::MethodAnalysisRequest,
    jarde_jvm::method_ir::MethodIrAnalysis,
    class_source::ClassSourceAssemblyContext,
) {
    named_fixture(
        jar,
        "nested/UseInner",
        "(Lnested/SimpleOuter;I)Ljava/lang/Object;",
    )
}

fn assert_raw_member_path(
    jar: &[u8],
    descriptor: &str,
    expected_owner: &str,
    expected_path: &[&str],
) {
    let (snapshot, request, analyzed, context) = named_fixture(jar, "p/Use", descriptor);
    let targets = read_class_source_member_inner_targets(
        std::slice::from_ref(&snapshot),
        &request,
        analyzed.ir(),
        &context,
        &mut Vec::new(),
        &mut test_budget(),
    )
    .unwrap();
    let [target] = targets.as_slice() else {
        panic!("one exact raw member target is required: {targets:?}");
    };
    assert_eq!(
        serde_json::to_value(&target.owner).unwrap(),
        serde_json::to_value(JvmBytes::from_unicode(expected_owner)).unwrap()
    );
    assert_eq!(
        target
            .source_type_path
            .iter()
            .map(|s| s.source_name.as_str())
            .collect::<Vec<_>>(),
        expected_path
    );
    let code = analyzed.ir().code().unwrap();
    let pool = analyzed.ir().constant_pool();
    assert!(
        code.instructions
            .iter()
            .filter_map(|i| i.constant_pool_index)
            .any(|index| {
                matches!(jarde_reader::classfile::cp_entry(pool, index).map(|e| &e.kind),
            Ok(jarde_reader::classfile::CpEntryKind::MethodRef { owner, name, .. })
                if owner == &JvmBytes::from_unicode(expected_owner) && name.0 == b"<init>")
            })
    );
}

#[test]
fn s1_raw_member_path_top_level_enclosing_uses_mutf8_identity() {
    assert_raw_member_path(
        include_bytes!("../../../tests/fixtures/s1-raw-member-paths/simple/input.jar"),
        "(Lp/𐐀Outer;I)Lp/𐐀Outer$Inner;",
        "p/𐐀Outer$Inner",
        &["p.𐐀Outer", "p.𐐀Outer.Inner"],
    );
}

#[test]
fn s1_raw_member_path_generic_static_enclosing_uses_mutf8_identity() {
    assert_raw_member_path(
        include_bytes!("../../../tests/fixtures/s1-raw-member-paths/generic/input.jar"),
        "(Lp/Outer$𐐀A;I)Lp/Outer$𐐀A$Generic;",
        "p/Outer$𐐀A$Generic",
        &["p.Outer", "p.Outer.𐐀A", "p.Outer.𐐀A.Generic"],
    );
}

fn named_fixture(
    jar: &[u8],
    caller_name: &str,
    method_descriptor: &str,
) -> (
    ArtifactSnapshot,
    crate::ir::MethodAnalysisRequest,
    jarde_jvm::method_ir::MethodIrAnalysis,
    class_source::ClassSourceAssemblyContext,
) {
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut test_budget())
        .unwrap();
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: jarde_reader::view::LoaderId("app".to_owned()),
    };
    let report = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(caller_name),
                },
                environment: environment.clone(),
            },
            &mut test_budget(),
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("caller selection must be unique: {other:?}"),
    };
    let mut budget = test_budget();
    let (caller, _) = read_definition(&snapshot, &report.class, &mut budget).unwrap();
    let pool = class_constant_pool(&caller.bytes, &budget).unwrap();
    let shells: Vec<_> = caller
        .facts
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
    let context = class_source::read_class_source_assembly_context(
        &caller.bytes,
        &shells,
        &pool,
        &mut budget,
    )
    .unwrap();
    let caller_definition = report.class.clone();
    let request = crate::ir::MethodAnalysisRequest {
        environment: environment.build(std::slice::from_ref(&snapshot)).unwrap(),
        method: PhysicalMethodId {
            owner: caller_definition,
            name: JvmBytes(b"make".to_vec()),
            descriptor: JvmBytes::from_unicode(method_descriptor),
        },
        stages: MethodOperation::Recovery.stages().to_vec(),
    };
    let analyzed =
        jarde_jvm::analyze_method_ir(std::slice::from_ref(&snapshot), &request, &mut budget)
            .unwrap();
    (snapshot, request, analyzed, context)
}

fn jar_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut zip = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = zip
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        zip.finish().unwrap();
    }
    output.into_inner()
}

fn duplicate_target_jar() -> Vec<u8> {
    jar_of(&[
        (b"nested/SimpleOuter.class", OUTER),
        (b"nested/UseInner.class", CALLER),
        (b"nested/SimpleOuter$Inner.class", INNER),
        (b"nested/SimpleOuter$Inner.class", INNER),
    ])
}

fn matrix_jar(outer_a: &[u8], duplicate_a: bool) -> Vec<u8> {
    matrix_jar_variant(outer_a, duplicate_a, None)
}

fn matrix_jar_variant(outer_a: &[u8], duplicate_a: bool, omitted_class: Option<&str>) -> Vec<u8> {
    let mut entries = vec![
        (b"matrix/Outer.class".as_slice(), MATRIX_OUTER),
        (b"matrix/Outer$A.class".as_slice(), outer_a),
        (b"matrix/Outer$A$Plain.class".as_slice(), MATRIX_PLAIN),
        (b"matrix/Outer$A$Generic.class".as_slice(), MATRIX_GENERIC),
    ];
    if let Some(omitted_class) = omitted_class {
        entries.retain(|(name, _)| *name != omitted_class.as_bytes());
    }
    if duplicate_a {
        entries.push((b"matrix/Outer$A.class".as_slice(), outer_a));
    }
    let caller_paths = MATRIX_CALLERS
        .iter()
        .map(|(name, _)| format!("matrix/{name}.class"))
        .collect::<Vec<_>>();
    for (path, (_, bytes)) in caller_paths.iter().zip(&MATRIX_CALLERS) {
        entries.push((path.as_bytes(), bytes));
    }
    jar_of(&entries)
}

fn wrong_matrix_a_relation() -> Vec<u8> {
    let mut bytes = MATRIX_A.to_vec();
    let mut budget = test_budget();
    let facts = class_member_facts(MATRIX_A, &mut budget).unwrap();
    let pool = class_constant_pool(MATRIX_A, &budget).unwrap();
    let inner_classes = facts
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"InnerClasses")
        .expect("matrix A carries its nested member rows");
    let content_start = usize::try_from(inner_classes.content_span.start).unwrap();
    let content_end = content_start + usize::try_from(inner_classes.content_span.length).unwrap();
    let entries = &bytes[content_start..content_end];
    let count = usize::from(u16::from_be_bytes([entries[0], entries[1]]));
    let matching_rows = (0..count)
        .filter(|index| {
            let at = 2 + index * 8;
            let class_index = u16::from_be_bytes([entries[at], entries[at + 1]]);
            jarde_reader::classfile::cp_class_name(&pool, class_index)
                .is_ok_and(|name| name.0 == b"matrix/Outer$A")
        })
        .collect::<Vec<_>>();
    let [row] = matching_rows.as_slice() else {
        panic!("matrix A has one self row in InnerClasses");
    };
    let outer_index = content_start + 2 + *row * 8 + 2;
    bytes[outer_index..outer_index + 2].copy_from_slice(&0_u16.to_be_bytes());
    bytes
}

fn matrix_fixture(
    jar: &[u8],
    caller_name: &str,
    method_descriptor: &[u8],
) -> (
    ArtifactSnapshot,
    crate::ir::MethodAnalysisRequest,
    jarde_jvm::method_ir::MethodIrAnalysis,
    class_source::ClassSourceAssemblyContext,
    class_source::ClassSourceReport,
) {
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut test_budget())
        .unwrap();
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: jarde_reader::view::LoaderId("app".to_owned()),
    };
    let report = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(format!("matrix/{caller_name}")),
                },
                environment: environment.clone(),
            },
            &mut test_budget(),
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("matrix caller selection must be unique: {other:?}"),
    };
    let mut budget = test_budget();
    let (caller, _) = read_definition(&snapshot, &report.class, &mut budget).unwrap();
    let pool = class_constant_pool(&caller.bytes, &budget).unwrap();
    let shells: Vec<_> = caller
        .facts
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
    let context = class_source::read_class_source_assembly_context(
        &caller.bytes,
        &shells,
        &pool,
        &mut budget,
    )
    .unwrap();
    let caller_definition = report.class.clone();
    let request = crate::ir::MethodAnalysisRequest {
        environment: environment.build(std::slice::from_ref(&snapshot)).unwrap(),
        method: PhysicalMethodId {
            owner: caller_definition,
            name: JvmBytes(b"make".to_vec()),
            descriptor: JvmBytes(method_descriptor.to_vec()),
        },
        stages: MethodOperation::Recovery.stages().to_vec(),
    };
    let analyzed =
        jarde_jvm::analyze_method_ir(std::slice::from_ref(&snapshot), &request, &mut budget)
            .unwrap();
    (snapshot, request, analyzed, context, report)
}

fn wrong_matrix_a_signature() -> Vec<u8> {
    let mut bytes = MATRIX_A.to_vec();
    let original = b"<T:Ljava/lang/Object;>Ljava/lang/Object;";
    let replacement = b"<T:Ljava/lang/Number;>Ljava/lang/Object;";
    assert_eq!(original.len(), replacement.len());
    let matches: Vec<_> = bytes
        .windows(original.len())
        .enumerate()
        .filter_map(|(index, window)| (window == original).then_some(index))
        .collect();
    let [index] = matches.as_slice() else {
        panic!("matrix A has one class Signature byte sequence");
    };
    bytes[*index..*index + original.len()].copy_from_slice(replacement);
    bytes
}

fn caller_without_inner_classes_jar() -> Vec<u8> {
    let mut budget = test_budget();
    let facts = class_member_facts(CALLER, &mut budget).unwrap();
    let [attribute] = facts.attributes.as_slice() else {
        panic!("the frozen caller has one class attribute");
    };
    assert_eq!(attribute.name.raw().0, b"InnerClasses");
    let start = usize::try_from(attribute.span.start).unwrap();
    let end = start + usize::try_from(attribute.span.length).unwrap();
    let mut caller = CALLER.to_vec();
    caller[start - 2..start].copy_from_slice(&0_u16.to_be_bytes());
    caller.drain(start..end);
    assert!(
        class_member_facts(&caller, &mut budget)
            .unwrap()
            .attributes
            .is_empty()
    );
    jar_of(&[
        (b"nested/SimpleOuter.class", OUTER),
        (b"nested/UseInner.class", &caller),
        (b"nested/SimpleOuter$Inner.class", INNER),
        (b"nested/InnerRunner.class", RUNNER),
    ])
}

#[test]
fn selected_target_is_required_and_ambiguous_definitions_do_not_prove() {
    for (jar, expected) in [
        (FULL_JAR.to_vec(), 1),
        (MISSING_JAR.to_vec(), 0),
        (WRONG_RELATION_JAR.to_vec(), 0),
        (WRONG_OUTER_RELATION_JAR.to_vec(), 0),
        (duplicate_target_jar(), 0),
    ] {
        let (snapshot, request, analyzed, context) = fixture(&jar);
        let targets = read_class_source_member_inner_targets(
            std::slice::from_ref(&snapshot),
            &request,
            analyzed.ir(),
            &context,
            &mut Vec::new(),
            &mut test_budget(),
        )
        .unwrap();
        assert_eq!(targets.len(), expected);
        if let [target] = targets.as_slice() {
            assert_eq!(target.owner.0, b"nested/SimpleOuter$Inner");
            assert_eq!(target.constructor_descriptor.0, b"(Lnested/SimpleOuter;I)V");
            assert_eq!(target.definition.snapshot(), snapshot.id());
        }
    }
}

#[test]
fn caller_relation_is_optional_but_a_present_row_must_agree() {
    let absent_jar = caller_without_inner_classes_jar();
    let (absent_snapshot, absent_request, absent_analyzed, absent_context) = fixture(&absent_jar);
    assert!(absent_context.inner_classes.is_empty());
    let targets = read_class_source_member_inner_targets(
        std::slice::from_ref(&absent_snapshot),
        &absent_request,
        absent_analyzed.ir(),
        &absent_context,
        &mut Vec::new(),
        &mut test_budget(),
    )
    .unwrap();
    assert_eq!(
        targets.len(),
        1,
        "the selected target's own relation proves membership"
    );

    let (snapshot, request, analyzed, context) = fixture(FULL_JAR);
    let mut contradictory = context.clone();
    let row = contradictory
        .inner_classes
        .iter_mut()
        .find(|row| {
            row.inner_name
                .as_ref()
                .is_some_and(|name| name.0 == b"Inner")
        })
        .unwrap();
    row.outer_class_index = 0;
    assert!(
        read_class_source_member_inner_targets(
            std::slice::from_ref(&snapshot),
            &request,
            analyzed.ir(),
            &contradictory,
            &mut Vec::new(),
            &mut test_budget(),
        )
        .unwrap()
        .is_empty()
    );

    let mut duplicate = context.clone();
    duplicate
        .inner_classes
        .push(context.inner_classes[0].clone());
    assert!(
        read_class_source_member_inner_targets(
            std::slice::from_ref(&snapshot),
            &request,
            analyzed.ir(),
            &duplicate,
            &mut Vec::new(),
            &mut test_budget(),
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn generic_outer_path_and_all_member_call_shapes_remain_selected_and_emittable() {
    let jar = matrix_jar(MATRIX_A, false);
    for (caller_name, descriptor, expected_header, expected_target, generic_diamond) in [
        (
            "UsePlainRaw",
            b"(Lmatrix/Outer$A;I)Ljava/lang/Object;".as_slice(),
            "java.lang.Object make(matrix.Outer.A arg0, int arg1)",
            "matrix/Outer$A$Plain",
            false,
        ),
        (
            "UsePlain",
            b"(Lmatrix/Outer$A;I)Ljava/lang/Object;".as_slice(),
            "java.lang.Object make(matrix.Outer.A<java.lang.String> arg0, int arg1)",
            "matrix/Outer$A$Plain",
            false,
        ),
        (
            "UseGenericObject",
            b"(Lmatrix/Outer$A;I)Ljava/lang/Object;".as_slice(),
            "java.lang.Object make(matrix.Outer.A<java.lang.String> arg0, int arg1)",
            "matrix/Outer$A$Generic",
            true,
        ),
        (
            "UseGenericTyped",
            b"(Lmatrix/Outer$A;I)Lmatrix/Outer$A$Generic;".as_slice(),
            "matrix.Outer.A<java.lang.String>.Generic<java.lang.Integer> make(",
            "matrix/Outer$A$Generic",
            true,
        ),
    ] {
        let (snapshot, request, analyzed, context, report) =
            matrix_fixture(&jar, caller_name, descriptor);
        let targets = read_class_source_member_inner_targets(
            std::slice::from_ref(&snapshot),
            &request,
            analyzed.ir(),
            &context,
            &mut Vec::new(),
            &mut test_budget(),
        )
        .unwrap();
        let [target] = targets.as_slice() else {
            panic!("{caller_name} must resolve one selected member target: {targets:?}");
        };
        assert_eq!(target.owner, JvmBytes::from_unicode(expected_target));
        assert_eq!(
            target
                .source_type_path
                .iter()
                .map(|segment| segment.source_name.as_str())
                .collect::<Vec<_>>(),
            [
                "matrix.Outer",
                "matrix.Outer.A",
                if expected_target.ends_with("Plain") {
                    "matrix.Outer.A.Plain"
                } else {
                    "matrix.Outer.A.Generic"
                }
            ]
        );
        assert_eq!(target.generic_diamond, generic_diamond);

        let method = report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == b"make")
            .expect("matrix caller publishes make");
        let declaration = method.declaration.as_deref().unwrap_or_default();
        assert!(
            declaration.contains(expected_header),
            "{caller_name}: {declaration}"
        );
        assert!(
            method.text.contains("matrix.Outer.A.mark(arg1)"),
            "{caller_name}: {}",
            method.text
        );
        if expected_target.ends_with("Plain") {
            assert!(
                method.text.contains(".new Plain("),
                "{caller_name}: {}",
                method.text
            );
        } else {
            assert!(
                method.text.contains(".new Generic<>("),
                "{caller_name}: {}",
                method.text
            );
        }
        let class_source::ClassSourceOutcome::Recovered { .. } = &method.outcome else {
            panic!("{caller_name} body must be recovered");
        };
        let evidence = jarde_java::RecoveryEvidenceRequest::essential()
            .with_kind(jarde_java::RecoveryEvidenceKind::RuleDetails);
        let mut options = MethodRecoveryOptions::for_source_target(crate::SourceTarget::JAVA_8);
        options.assembly_context = Some(&context);
        options.include_class_source_candidates = true;
        options.prove_generic_return = true;
        let (detailed, class_source_candidates) = recovery_from_with_class_candidates(
            std::slice::from_ref(&snapshot),
            MethodRecoveryCall {
                request: &request,
                callee_class: CalleeClass::None,
                evidence: &evidence,
            },
            analyzed,
            options,
            None,
            &mut test_budget(),
        )
        .unwrap();
        let generic_return = class_source_candidates.generic_return;
        assert!(generic_return.is_some_and(|candidate| candidate.is_member_creation()));
        let report = detailed.recovery();
        let [new_record] = report.news.as_slice() else {
            panic!(
                "{caller_name} must retain one physical new@1 record: {:?}",
                report.news
            );
        };
        assert!(new_record.presented);
        assert_eq!(new_record.class.0, expected_target.as_bytes());
        assert_eq!(new_record.arguments.len(), 2);
        assert_eq!(new_record.arguments[0], 5, "physical outer argument BCI");
        assert!(new_record.arguments[0] < new_record.arguments[1]);
        assert!(new_record.head < new_record.arguments[0]);
        assert!(new_record.constructor.unwrap() > new_record.arguments[1]);
    }
}

#[test]
fn malformed_generic_outer_signature_and_ambiguous_outer_definitions_do_not_prove() {
    let wrong_signature = wrong_matrix_a_signature();
    let wrong_relation = wrong_matrix_a_relation();
    for jar in [
        matrix_jar(&wrong_signature, false),
        matrix_jar(&wrong_relation, false),
        matrix_jar(MATRIX_A, true),
        matrix_jar_variant(MATRIX_A, false, Some("matrix/Outer$A$Plain.class")),
        matrix_jar_variant(MATRIX_A, false, Some("matrix/Outer.class")),
    ] {
        let (snapshot, request, analyzed, context, _) =
            matrix_fixture(&jar, "UsePlain", b"(Lmatrix/Outer$A;I)Ljava/lang/Object;");
        let targets = read_class_source_member_inner_targets(
            std::slice::from_ref(&snapshot),
            &request,
            analyzed.ir(),
            &context,
            &mut Vec::new(),
            &mut test_budget(),
        )
        .unwrap();
        assert!(targets.is_empty());
    }
}

#[test]
fn target_selection_observes_budget_and_cancellation() {
    let (snapshot, request, analyzed, context) = fixture(FULL_JAR);
    let mut limits = test_budget().limits().clone();
    limits.class_headers = 0;
    let error = read_class_source_member_inner_targets(
        std::slice::from_ref(&snapshot),
        &request,
        analyzed.ir(),
        &context,
        &mut Vec::new(),
        &mut Budget::new(limits),
    )
    .unwrap_err();
    assert!(matches!(error, Error::BudgetExceeded { .. }));

    let cancellation = jarde_reader::budget::CancellationToken::new();
    cancellation.cancel();
    let error = read_class_source_member_inner_targets(
        std::slice::from_ref(&snapshot),
        &request,
        analyzed.ir(),
        &context,
        &mut Vec::new(),
        &mut Budget::with_cancellation_token(test_budget().limits().clone(), cancellation),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Cancelled { .. }));
}
