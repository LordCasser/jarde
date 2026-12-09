use super::*;
use jarde_reader::budget::{CancellationToken, Limits};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const COMMON: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/changes/recover-common-instance-array-initializers/results/controls-baseline-root-v1/cases/javac8-original/classes/CommonDirectSuperByteArray.class"
);
const DIFFERENT: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/changes/recover-common-instance-array-initializers/results/controls-baseline-root-v1/cases/javac8-original/classes/DifferentRhsByteArray.class"
);
const DELEGATING: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/changes/recover-common-instance-array-initializers/results/controls-baseline-root-v1/cases/javac8-original/classes/ThisDelegatingByteArray.class"
);
const REVERSED: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/changes/recover-common-instance-array-initializers/results/controls-baseline-root-v1/cases/javac8-original/classes/ReverseFieldOrderByteArray.class"
);
const SINGLETON: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-10/array-field-initializers-literal/baseline-root-v1/cases/javac8-original/classes/ArrayFieldLiteral.class"
);
const NO_CLINIT: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/changes/recover-common-instance-array-initializers/results/no-clinit-super-args-v1/baseline-root-v2/cases/javac8-original/classes/CommonNoClinitArrayInit.class"
);

fn limits() -> Limits {
    Limits {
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
    }
}

fn one_class_jar(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    let mut zip = ZipArchiveWriter::new(&mut output);
    let (mut entry, config) = zip
        .new_file(EntryPath::verbatim(format!("{name}.class").into_bytes()))
        .compression_method(CompressionMethod::new(0))
        .start()
        .unwrap();
    let mut writer = config.wrap(&mut entry);
    writer.write_all(bytes).unwrap();
    let (_, descriptor) = writer.finish().unwrap();
    entry.finish(descriptor).unwrap();
    zip.finish().unwrap();
    output.into_inner()
}

fn read_u2(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]))
}

fn class_with_nonstatic_constant_value(bytes: &[u8]) -> Vec<u8> {
    let cp_count = read_u2(bytes, 8);
    let mut cp_end = 10;
    let mut index = 1;
    while index < cp_count {
        let tag = bytes[cp_end];
        cp_end += 1;
        match tag {
            1 => {
                let length = read_u2(bytes, cp_end);
                cp_end += 2;
                cp_end += length;
            }
            3 | 4 => cp_end += 4,
            5 | 6 => {
                cp_end += 8;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => cp_end += 2,
            9 | 10 | 11 | 12 | 17 | 18 => cp_end += 4,
            15 => cp_end += 3,
            _ => panic!("unexpected constant-pool tag {tag}"),
        }
        index += 1;
    }
    let constant_value_name = cp_count;
    let marker_name = cp_count + 1;
    let int_descriptor = cp_count + 2;
    let integer_value = cp_count + 3;
    let mut extra = Vec::new();
    for name in [
        b"ConstantValue".as_slice(),
        b"marker".as_slice(),
        b"I".as_slice(),
    ] {
        extra.push(1);
        extra.extend_from_slice(&u16::try_from(name.len()).unwrap().to_be_bytes());
        extra.extend_from_slice(name);
    }
    extra.push(3);
    extra.extend_from_slice(&1i32.to_be_bytes());
    let mut rewritten = Vec::with_capacity(bytes.len() + extra.len() + 18);
    rewritten.extend_from_slice(&bytes[..8]);
    rewritten.extend_from_slice(&u16::try_from(cp_count + 4).unwrap().to_be_bytes());
    rewritten.extend_from_slice(&bytes[10..cp_end]);
    rewritten.extend_from_slice(&extra);
    rewritten.extend_from_slice(&bytes[cp_end..]);

    let mut cursor = cp_end + extra.len() + 6; // access flags, this_class, super_class
    let interfaces = read_u2(&rewritten, cursor);
    cursor += 2 + interfaces * 2;
    let field_count_at = cursor;
    let field_count = read_u2(&rewritten, cursor);
    cursor += 2;
    for _ in 0..field_count {
        cursor += 6;
        let attributes = read_u2(&rewritten, cursor);
        cursor += 2;
        for _ in 0..attributes {
            let length = (rewritten[cursor + 2] as usize) << 24
                | (rewritten[cursor + 3] as usize) << 16
                | (rewritten[cursor + 4] as usize) << 8
                | rewritten[cursor + 5] as usize;
            cursor += 6 + length;
        }
    }
    rewritten[field_count_at..field_count_at + 2]
        .copy_from_slice(&u16::try_from(field_count + 1).unwrap().to_be_bytes());
    let mut field = Vec::with_capacity(16);
    field.extend_from_slice(&0u16.to_be_bytes()); // package-private, non-static
    field.extend_from_slice(&u16::try_from(marker_name).unwrap().to_be_bytes());
    field.extend_from_slice(&u16::try_from(int_descriptor).unwrap().to_be_bytes());
    field.extend_from_slice(&1u16.to_be_bytes());
    field.extend_from_slice(&u16::try_from(constant_value_name).unwrap().to_be_bytes());
    field.extend_from_slice(&2u32.to_be_bytes());
    field.extend_from_slice(&u16::try_from(integer_value).unwrap().to_be_bytes());
    rewritten.splice(cursor..cursor, field);
    rewritten
}

fn source_for(name: &str, bytes: &[u8], budget: &mut Budget) -> ClassSourceReport {
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(one_class_jar(name, bytes)), budget)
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
        loader: LoaderId("app".to_owned()),
    };
    let OperationOutcome::Performed(report) = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(name),
                },
                environment,
            },
            budget,
        )
        .unwrap()
    else {
        panic!("complete fixture should produce a class-source report")
    };
    report
}

#[test]
fn s1_raw_instance_array_helper_and_owner_identity_keep_the_common_projection() {
    for (owner, bytes) in [
        (
            "p/Use",
            include_bytes!("../../../tests/fixtures/s1-raw-projections/array-helper/Use.class")
                .as_slice(),
        ),
        (
            "p/𐐀Use",
            include_bytes!("../../../tests/fixtures/s1-raw-projections/array-owner/𐐀Use.class")
                .as_slice(),
        ),
    ] {
        let report = source_for(owner, bytes, &mut Budget::new(limits()));
        assert!(
            report.fields.iter().any(|field| field
                .declaration
                .as_deref()
                .is_some_and(|text| text.contains("new byte[]"))),
            "{owner}: {}",
            report.text
        );
        assert_eq!(report.projection_inputs.member_texts.len(), 2);
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
        assert!(
            report
                .methods
                .iter()
                .filter(|method| method.item.identity.name.0 == b"<init>")
                .all(|method| method.text.contains("this.bytes = new byte[]")),
            "physical constructor text must remain available"
        );
    }
}

#[test]
fn direct_constructor_group_and_single_constructor_literal_are_projected() {
    let mut budget = Budget::new(limits());
    let common = source_for("CommonDirectSuperByteArray", COMMON, &mut budget);
    assert!(
        common
            .text
            .contains("byte[] bytes = new byte[]{mark(10), mark(20)};")
    );
    assert!(!common.text.contains("this.bytes = new byte[]"));
    assert!(common.text.contains("\n        super();\n"));
    assert!(matches!(common.execution, ExecutionReport::Complete { .. }));
    for method in common
        .methods
        .iter()
        .filter(|method| method.item.identity.name.0 == b"<init>")
    {
        let staged = common
            .projection_inputs
            .member_texts
            .iter()
            .find(|member| member.member == method.item.index)
            .expect("each promoted physical constructor has one projected member text");
        assert!(
            staged.emission.is_none(),
            "text-only constructor projection must not invent body anchors"
        );
        assert!(
            method.text.contains("this.bytes = new byte[]"),
            "physical method text remains unchanged"
        );
    }

    let mut budget = Budget::new(limits());
    let singleton = source_for("ArrayFieldLiteral", SINGLETON, &mut budget);
    assert!(
        singleton
            .text
            .contains("byte[] b = new byte[]{40, 50, 60};")
    );
    assert!(!singleton.text.contains("this.b = new byte[]"));
}

#[test]
fn no_clinit_two_constructor_group_preserves_super_calls_suffixes_and_physical_maps() {
    let mut budget = Budget::new(limits());
    let report = source_for("CommonNoClinitArrayInit", NO_CLINIT, &mut budget);

    assert!(
        !report
            .methods
            .iter()
            .any(|method| method.item.identity.name.0 == b"<clinit>")
    );
    assert_eq!(
        report.methods.len(),
        4,
        "the complete physical method table remains visible"
    );
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.identity.name.0 == b"mark")
    );
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.identity.name.0 == b"run")
    );
    assert!(report.text.contains("static byte mark"));
    assert!(report.text.contains("static byte run"));
    let arrays: Vec<_> = report
        .fields
        .iter()
        .filter(|field| field.item.name.raw().0 == b"first" || field.item.name.raw().0 == b"second")
        .collect();
    assert_eq!(arrays.len(), 2);
    assert_eq!(
        arrays
            .iter()
            .map(|field| (field.item.index, field.item.name.raw().0.as_slice()))
            .collect::<Vec<_>>(),
        vec![(1, b"first".as_slice()), (2, b"second".as_slice())]
    );
    assert!(arrays.iter().all(|field| {
        field
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("new byte[]"))
    }));
    assert!(report.text.contains("final byte[] first = new byte[]"));
    assert!(report.text.contains("final byte[] second = new byte[]"));

    let constructors: Vec<_> = report
        .methods
        .iter()
        .filter(|method| method.item.identity.name.0 == b"<init>")
        .collect();
    assert_eq!(constructors.len(), 2);
    let no_arg = constructors
        .iter()
        .find(|method| method.item.identity.descriptor.0 == b"()V")
        .unwrap();
    let with_arg = constructors
        .iter()
        .find(|method| method.item.identity.descriptor.0 == b"(I)V")
        .unwrap();
    assert!(no_arg.text.contains("super(7);"));
    assert!(with_arg.text.contains("super(arg1);"));
    for method in [&no_arg, &with_arg] {
        assert!(method.text.contains("mark(11)"));
        assert!(method.text.contains("mark(12)"));
        assert!(method.text.contains("run(21)"));
        assert!(method.text.contains("this.first = new byte[]"));
        assert!(method.text.contains("this.second = new byte[]"));
        let class_source::ClassSourceOutcome::Recovered {
            report: recovered, ..
        } = &method.outcome
        else {
            panic!("the physical constructor recovery remains available")
        };
        for (bci, spelling) in [
            (
                if method.item.identity.descriptor.0 == b"()V" {
                    26
                } else {
                    25
                },
                "this.first = new byte[]",
            ),
            (
                if method.item.identity.descriptor.0 == b"()V" {
                    41
                } else {
                    40
                },
                "this.second = new byte[]",
            ),
        ] {
            assert!(
                recovered
                    .source_map
                    .of_bci(bci)
                    .iter()
                    .any(|segment| { segment.text(&recovered.text).contains(spelling) }),
                "original putfield BCI {bci} remains in the physical recovery map"
            );
        }
    }
    assert!(
        no_arg
            .text
            .contains("CommonNoClinitArrayInit.trace = CommonNoClinitArrayInit.trace * 31 + 91;")
    );
    assert!(
        with_arg
            .text
            .contains("CommonNoClinitArrayInit.trace = CommonNoClinitArrayInit.trace * 31 + arg1;")
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
}

#[test]
fn unequal_this_delegating_and_reverse_order_groups_keep_constructor_writes() {
    for (name, bytes, field) in [
        ("DifferentRhsByteArray", DIFFERENT, "bytes"),
        ("ThisDelegatingByteArray", DELEGATING, "bytes"),
        ("ReverseFieldOrderByteArray", REVERSED, "first"),
    ] {
        let mut budget = Budget::new(limits());
        let report = source_for(name, bytes, &mut budget);
        assert!(
            !report
                .text
                .contains(&format!("byte[] {field} = new byte[]")),
            "{name}"
        );
        assert!(
            report.text.contains(&format!("this.{field} = new byte[]")),
            "{name}"
        );
    }
}

#[test]
fn constant_value_on_any_nonstatic_field_refuses_the_whole_group() {
    let bytes = class_with_nonstatic_constant_value(COMMON);
    let mut budget = Budget::new(limits());
    let report = source_for("CommonDirectSuperByteArray", &bytes, &mut budget);
    assert!(!report.text.contains("byte[] bytes = new byte[]"));
    assert!(report.text.contains("this.bytes = new byte[]"));
}

#[test]
fn public_class_source_budget_stop_does_not_publish_a_partial_field_group() {
    let engine = Engine::new();
    let mut open_budget = Budget::new(limits());
    let snapshot = engine
        .open(
            ArtifactInput::bytes(one_class_jar("CommonDirectSuperByteArray", COMMON)),
            &mut open_budget,
        )
        .unwrap();
    let mut constrained = limits();
    constrained.analysis_steps = 0;
    let mut budget = Budget::new(constrained);
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("CommonDirectSuperByteArray"),
                },
                environment,
            },
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => {
            assert!(!report.text.contains("byte[] bytes = new byte[]"));
            assert!(!matches!(
                report.execution,
                ExecutionReport::Complete { .. }
            ));
        }
        OperationOutcome::Incomplete(candidates) | OperationOutcome::Ambiguous(candidates) => {
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Partial { .. } | ExecutionReport::Cancelled { .. }
            ));
        }
    }
}

#[test]
fn public_class_source_honors_pre_cancelled_request() {
    let engine = Engine::new();
    let mut open_budget = Budget::new(limits());
    let snapshot = engine
        .open(
            ArtifactInput::bytes(one_class_jar("CommonDirectSuperByteArray", COMMON)),
            &mut open_budget,
        )
        .unwrap();
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let mut cancelled = Budget::with_cancellation_token(limits(), cancellation);
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let outcome = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("CommonDirectSuperByteArray"),
                },
                environment,
            },
            &mut cancelled,
        )
        .unwrap();
    let execution = match outcome {
        OperationOutcome::Performed(report) => report.execution,
        OperationOutcome::Incomplete(candidates) | OperationOutcome::Ambiguous(candidates) => {
            candidates.execution
        }
    };
    assert!(matches!(execution, ExecutionReport::Cancelled { .. }));
}
type TransactionMethodAst = (
    PhysicalMethodId,
    jarde_java::report::ClassSourceMethodAst,
    Option<jarde_java::report::GenericConstructorCandidate>,
    Option<jarde_java::report::AnonymousAllocationScan>,
);

fn transaction_sample() -> (
    ClassSourceReport,
    ClassMemberFacts,
    Vec<TransactionMethodAst>,
) {
    let mut budget = Budget::new(limits());
    let mut report = source_for("CommonNoClinitArrayInit", NO_CLINIT, &mut budget);
    for field in &mut report.fields {
        if let Some(text) = &field.declaration
            && let Some((declaration, _)) = text.split_once(" = new byte[]")
        {
            field.declaration = Some(declaration.to_owned());
        }
    }
    assert!(report.fields.iter().all(|field| {
        field
            .declaration
            .as_ref()
            .is_none_or(|text| !text.contains('='))
    }));
    let snapshot = Engine::new()
        .open(
            ArtifactInput::bytes(one_class_jar("CommonNoClinitArrayInit", NO_CLINIT)),
            &mut budget,
        )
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
        loader: LoaderId("app".into()),
    }
    .build(std::slice::from_ref(&snapshot))
    .unwrap();
    let mut asts = Vec::new();
    for method in report
        .methods
        .iter()
        .filter(|method| method.item.identity.name.0 == b"<init>")
    {
        let identity = method.item.identity.clone();
        let analyzed = jarde_jvm::analyze_method_ir(
            std::slice::from_ref(&snapshot),
            &crate::ir::MethodAnalysisRequest {
                environment: environment.clone(),
                method: identity.clone(),
                stages: AnalysisStage::ALL.to_vec(),
            },
            &mut budget,
        )
        .unwrap();
        let facts = recovery_facts(analyzed.ir().declaration(), analyzed.ir().code(), &identity);
        let recovery = jarde_java::report::recover_for_class_source(
            &jarde_java::RecoveryRequest::new(
                analyzed.ir(),
                &facts,
                crate::SourceTarget::JAVA_8,
                environment.runtime.profile.clone(),
            ),
            &mut budget,
            jarde_java::report::ClassSourceOptions {
                ast_retention: jarde_java::report::ClassSourceAstRetention::All,
                ..Default::default()
            },
            None,
        );
        asts.push((
            identity,
            recovery.candidates.ast.expect("same-run constructor AST"),
            None,
            None,
        ));
    }
    assert_eq!(asts.len(), 2);
    let facts = jarde_reader::classfile::class_member_facts(NO_CLINIT, &mut budget).unwrap();
    (report, facts, asts)
}

#[test]
fn late_constructor_conflict_does_not_publish_staged_array_fields_or_members() {
    let (report, facts, asts) = transaction_sample();
    let mut fields = report.fields.clone();
    let original = fields.clone();
    let mut texts = vec![(u64::MAX, "existing unrelated member".to_owned())];
    let original_texts = texts.clone();
    let conflict = [report
        .methods
        .iter()
        .rfind(|method| method.item.identity.name.0 == b"<init>")
        .unwrap()
        .item
        .index];
    let mut budget = Budget::new(limits());
    let result = project_instance_array_initializer_group(
        InstanceArrayInitializerInput {
            declaration: report.declaration.as_ref().unwrap(),
            headers: &facts.methods,
            methods: &report.methods,
            asts: &asts,
            field_headers: &facts.fields,
            field_order: None,
            already_staged_members: &conflict,
        },
        &mut fields,
        &mut texts,
        &mut budget,
    );
    assert!(matches!(result, Ok(())), "late refusal is not a stop");
    assert!(
        budget.usage().output_bytes > 0,
        "field RHS and first constructor were staged before conflict"
    );
    assert_eq!(fields, original);
    assert_eq!(texts, original_texts);
    println!(
        "BT_LATE_CONFLICT output_bytes={}",
        budget.usage().output_bytes
    );
}

#[test]
fn late_output_budget_stop_does_not_publish_staged_array_fields_or_members() {
    let (report, facts, asts) = transaction_sample();
    let mut wide_fields = report.fields.clone();
    let mut wide_texts = Vec::new();
    let mut wide = Budget::new(limits());
    let result = project_instance_array_initializer_group(
        InstanceArrayInitializerInput {
            declaration: report.declaration.as_ref().unwrap(),
            headers: &facts.methods,
            methods: &report.methods,
            asts: &asts,
            field_headers: &facts.fields,
            field_order: None,
            already_staged_members: &[],
        },
        &mut wide_fields,
        &mut wide_texts,
        &mut wide,
    );
    assert!(result.is_ok(), "wide group must qualify");
    assert_eq!(
        wide_texts.len(),
        2,
        "same sample must really admit the complete group"
    );
    assert_ne!(wide_fields, report.fields);
    let mut stopped_limits = limits();
    stopped_limits.output_bytes = wide.usage().output_bytes - 1;
    let mut stopped = Budget::new(stopped_limits);
    let mut fields = report.fields.clone();
    let mut texts = Vec::new();
    let result = project_instance_array_initializer_group(
        InstanceArrayInitializerInput {
            declaration: report.declaration.as_ref().unwrap(),
            headers: &facts.methods,
            methods: &report.methods,
            asts: &asts,
            field_headers: &facts.fields,
            field_order: None,
            already_staged_members: &[],
        },
        &mut fields,
        &mut texts,
        &mut stopped,
    );
    assert!(
        matches!(result, Err(InitializerProjectionFailure::Error(_))),
        "last staging charge remains a typed ledger error"
    );
    assert!(
        stopped.usage().output_bytes > 0,
        "earlier field/member emission really happened"
    );
    assert_eq!(fields, report.fields);
    assert!(texts.is_empty());
    println!(
        "BT_LATE_OUTPUT wide={} stopped={} cap={}",
        wide.usage().output_bytes,
        stopped.usage().output_bytes,
        wide.usage().output_bytes - 1
    );
}
