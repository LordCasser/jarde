//! Public Engine/class-source regression for declared generic return candidates.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const OWNED_FIELD_CYCLE_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-owned-field-cycle-r1/classes/flow/OwnedFieldCycle.class"
);
const RETURN_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-return-consumption-r1/classes/flow/ReturnConsumptionControls.class"
);
const BASE_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/classes/flow/Base.class"
);
const CONFLICT_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-conflicting-return-r1/classes/flow/ConflictingReturnControls.class"
);
const FOO_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-bound-type-identities-r1/identity-a/classes/identity/Foo.class"
);
const HEADER_UNCLOSED_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/HeaderUnclosed.class"
);
const HEADER_CLOSED_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/HeaderClosed.class"
);
const HEADER_SHADOW_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/HeaderShadow.class"
);
const GENERIC_PARENT_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/GenericParent.class"
);
const TYPE_TAG_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/TypeTag.class"
);
const PLATFORM_CLASSES: &[(&[u8], &[u8])] = &[
    (
        b"java/io/Serializable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/io/Serializable.class"
        ),
    ),
    (
        b"java/lang/CharSequence.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/CharSequence.class"
        ),
    ),
    (
        b"java/lang/Cloneable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Cloneable.class"
        ),
    ),
    (
        b"java/lang/Comparable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Comparable.class"
        ),
    ),
    (
        b"java/lang/Iterable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Iterable.class"
        ),
    ),
    (
        b"java/lang/Object.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Object.class"
        ),
    ),
    (
        b"java/lang/String.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/String.class"
        ),
    ),
    (
        b"java/util/AbstractCollection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractCollection.class"
        ),
    ),
    (
        b"java/util/AbstractList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractList.class"
        ),
    ),
    (
        b"java/util/ArrayList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/ArrayList.class"
        ),
    ),
    (
        b"java/util/Collection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/Collection.class"
        ),
    ),
    (
        b"java/util/List.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/List.class"
        ),
    ),
    (
        b"java/util/RandomAccess.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/RandomAccess.class"
        ),
    ),
];

fn jar(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("fixture ZIP entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).expect("fixture bytes are written");
            let (_, descriptor) = writer.finish().expect("fixture entry closes");
            entry.finish(descriptor).expect("fixture record finishes");
        }
        archive.finish().expect("fixture ZIP closes");
    }
    output.into_inner()
}

fn class_request(
    snapshot: &ArtifactSnapshot,
    platform: &ArtifactSnapshot,
    class_name: &str,
) -> ClassSourceRequest {
    let root = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".to_owned()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let app = LoaderId("app".to_owned());
    let boot = LoaderId("boot".to_owned());
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::ExplicitDomains {
                domains: vec![
                    LoadDomain {
                        loader: app.clone(),
                        parent_loader: Some(boot.clone()),
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![root(snapshot)],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                    LoadDomain {
                        loader: boot,
                        parent_loader: None,
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![root(platform)],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                ],
                providers: Vec::new(),
            },
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: app,
        },
    }
}

fn one_field_instruction_bci(
    engine: &Engine,
    class_bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    opcode: u8,
) -> u32 {
    let mut budget = task_budget(&[]).expect("header inspection budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(class_bytes.to_vec()), &mut budget)
        .expect("frozen fixture class opens");
    let inspected = engine
        .inspect_header(
            &snapshot,
            ClassTarget::Root,
            &mut budget,
            InspectionMode::Strict,
        )
        .expect("fixture header is readable");
    let method = inspected
        .inspection
        .header
        .methods
        .iter()
        .find(|method| {
            method.name.raw().0.as_slice() == method_name
                && method.descriptor.raw().0.as_slice() == descriptor
        })
        .expect("the named physical method exists");
    let code = jarde_reader::classfile::method_code_facts(class_bytes, method, &mut budget)
        .expect("the method Code is readable");
    let matches = code
        .instructions
        .iter()
        .filter(|instruction| instruction.opcode == opcode)
        .map(|instruction| instruction.bci)
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "the minimal method has one matching field opcode"
    );
    matches[0]
}

#[test]
fn engine_class_source_presents_declared_return_candidates_and_preserves_conflicting_signature() {
    let engine = Engine::new();
    let app_bytes = jar(&[
        (b"flow/ReturnConsumptionControls.class", RETURN_CLASS),
        (b"flow/Base.class", BASE_CLASS),
        (b"flow/ConflictingReturnControls.class", CONFLICT_CLASS),
        (b"identity/Foo.class", FOO_CLASS),
    ]);
    let platform_bytes = jar(PLATFORM_CLASSES);
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("frozen application classes open");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("frozen platform headers open");
    let request = class_request(&app, &platform, "flow/ReturnConsumptionControls");
    let mut budget = task_budget(&[]).expect("default recovery budget");
    let OperationOutcome::Performed(report) = engine
        .class_source(&[app.clone(), platform.clone()], &request, &mut budget)
        .expect("class-source request is valid")
    else {
        panic!("the frozen class resolves uniquely");
    };

    println!(
        "CLASS_SOURCE_TEXT_BEGIN\n{}\nCLASS_SOURCE_TEXT_END",
        report.text
    );
    assert!(report.text.contains(
        "public static java.util.List<identity.Foo> returnParameter(java.util.List<identity.Foo> input)"
    ));
    assert!(
        report
            .text
            .contains("public static <T extends java.util.List<identity.Foo>> T echo(T input)")
    );
    assert!(
        report.text.contains(
            "public static java.util.List<identity.Foo> unchecked(java.lang.Object input)"
        )
    );
    assert!(report.text.contains(
        "public static java.util.List<identity.Foo> returnField(flow.Base<java.util.List<identity.Foo>> input)"
    ));
    assert_eq!(
        report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        4,
        "the staged class-source pass committed each of the four selected methods"
    );
    assert_eq!(report.projection_inputs.member_texts.len(), 4);
    for (name, required_bci) in [
        (b"returnParameter".as_slice(), 1),
        (b"echo".as_slice(), 1),
        (b"returnField".as_slice(), 4),
        (b"unchecked".as_slice(), 1),
    ] {
        let method = report
            .methods
            .iter()
            .find(|method| method.item.identity.name.0 == name)
            .expect("the selected method remains in the physical member table");
        let projected = report
            .projection_inputs
            .member_texts
            .iter()
            .find(|projected| projected.member == method.item.index)
            .expect("the method has a committed projected member text");
        assert!(report.text.contains(&projected.text));
        let emission = projected
            .emission
            .as_ref()
            .expect("declared method text retains its body emission");
        assert!(!emission.body.is_empty());
        assert!(!emission.segments.is_empty());
        let mut has_required_bci = false;
        for segment in &emission.segments {
            let start = usize::try_from(segment.start).expect("source offset fits usize");
            let end = usize::try_from(segment.end).expect("source offset fits usize");
            assert!(start < end, "emitted source segments are nonempty");
            assert!(
                end <= emission.body.len(),
                "segment stays inside emitted body"
            );
            assert!(emission.body.is_char_boundary(start));
            assert!(emission.body.is_char_boundary(end));
            has_required_bci |= segment.bcis.contains(&required_bci);
        }
        assert!(
            has_required_bci,
            "the projected emission keeps its physical BCI {required_bci}"
        );
    }
    for method in &report.methods {
        if matches!(
            method.item.name.raw().0.as_slice(),
            b"returnParameter" | b"echo" | b"returnField" | b"unchecked"
        ) {
            println!(
                "METHOD={:?} DESC={:?} DECL={:?}",
                method.item.name.raw().0,
                method.item.identity.descriptor.0,
                method.declaration
            );
            match &method.outcome {
                ClassSourceOutcome::Recovered { report: body, .. } => {
                    assert_eq!(
                        body.input_origin,
                        jarde_java::report::RecoveryInputOrigin::SelectedReads
                    );
                    assert_eq!(
                        body.content,
                        jarde_java::report::RecoveryContent::ContainsStatements
                    );
                    let source_bci = match method.item.name.raw().0.as_slice() {
                        b"returnParameter" | b"echo" => 1,
                        b"returnField" => 4,
                        b"unchecked" => 1,
                        _ => unreachable!(),
                    };
                    assert!(
                        !body.source_map.of_bci(source_bci).is_empty(),
                        "selected method BCI {source_bci} keeps source-map provenance"
                    );
                    println!("BODY_BEGIN\n{}\nBODY_END", body.text);
                    println!("SOURCE_MAP={:?}", body.source_map);
                }
                other => println!("OUTCOME={other:?}"),
            }
        }
    }
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    let conflict_request = class_request(&app, &platform, "flow/ConflictingReturnControls");
    let mut conflict_budget = task_budget(&[]).expect("default conflict recovery budget");
    let OperationOutcome::Performed(conflict) = engine
        .class_source(
            &[app.clone(), platform.clone()],
            &conflict_request,
            &mut conflict_budget,
        )
        .expect("conflict class-source request is valid")
    else {
        panic!("the frozen conflict class resolves uniquely");
    };
    println!(
        "CONFLICT_CLASS_SOURCE_TEXT_BEGIN\n{}\nCONFLICT_CLASS_SOURCE_TEXT_END",
        conflict.text
    );
    assert!(conflict.text.contains(
        "generic Signature projection refused for `conflict(Ljava/util/List;)Ljava/util/List;`: unsupported (ordinary_generic_source_unproved): returned parameter has a different generic source type"
    ));
    assert!(
        conflict
            .text
            .contains("public static java.util.List conflict(java.util.List source)")
    );
    assert!(!conflict.text.contains("List<identity.Foo> conflict"));
    assert_eq!(
        conflict
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        0,
        "the conflicting generic return did not commit a typed candidate"
    );
    for method in &conflict.methods {
        println!(
            "CONFLICT_METHOD={:?} DESC={:?} DECL={:?}",
            method.item.name.raw().0,
            method.item.identity.descriptor.0,
            method.declaration
        );
        match &method.outcome {
            ClassSourceOutcome::Recovered { report: body, .. } => {
                println!("CONFLICT_BODY_BEGIN\n{}\nCONFLICT_BODY_END", body.text);
                println!("CONFLICT_SOURCE_MAP={:?}", body.source_map);
            }
            other => println!("CONFLICT_OUTCOME={other:?}"),
        }
    }
    assert!(matches!(
        conflict.execution,
        ExecutionReport::Complete { .. }
    ));
}

#[test]
fn declared_class_header_stays_raw_when_a_class_variable_field_is_not_staged() {
    let engine = Engine::new();
    let app_bytes = jar(&[
        (b"flow/HeaderUnclosed.class", HEADER_UNCLOSED_CLASS),
        (b"flow/GenericParent.class", GENERIC_PARENT_CLASS),
        (b"flow/TypeTag.class", TYPE_TAG_CLASS),
    ]);
    let platform_bytes = jar(PLATFORM_CLASSES);
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("the application fixture opens");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("the frozen 13-header platform fixture opens");
    let request = class_request(&app, &platform, "flow/HeaderUnclosed");
    let mut budget = task_budget(&[]).expect("default class-source budget");
    let OperationOutcome::Performed(report) = engine
        .class_source(&[app.clone(), platform.clone()], &request, &mut budget)
        .expect("HeaderUnclosed class-source request is valid")
    else {
        panic!("the frozen class resolves uniquely")
    };

    println!(
        "UNCLOSED_HEADER_REPORT={}",
        serde_json::to_string(&report).unwrap()
    );
    // The generic echo forces the actual complete class member-use census.
    // GenericParent implements Serializable, so the legacy direct-parent projector's
    // single-parameter/no-interface shape rejects this Header. The class-level bound graph can
    // resolve that real edge from the frozen 13-header platform set. Its field has a
    // class-variable Signature and TYPE_USE annotation, so the field stage skips it. Do not
    // publish the dependent Header unless the field joins the same commit.
    assert!(
        report
            .text
            .contains("class HeaderUnclosed extends flow.GenericParent")
    );
    assert!(
        !report
            .text
            .contains("class HeaderUnclosed<T> extends flow.GenericParent<T>")
    );
    assert!(!report.text.contains("T value"));

    let closed_bytes = jar(&[
        (b"flow/HeaderClosed.class", HEADER_CLOSED_CLASS),
        (b"flow/GenericParent.class", GENERIC_PARENT_CLASS),
    ]);
    let closed_app = engine
        .open(ArtifactInput::bytes(closed_bytes), &mut open_budget)
        .unwrap();
    let closed_request = class_request(&closed_app, &platform, "flow/HeaderClosed");
    let OperationOutcome::Performed(closed) = engine
        .class_source(
            &[closed_app.clone(), platform.clone()],
            &closed_request,
            &mut task_budget(&[]).unwrap(),
        )
        .unwrap()
    else {
        panic!("the complete field-scope control resolves");
    };
    println!(
        "CLOSED_HEADER_REPORT={}",
        serde_json::to_string(&closed).unwrap()
    );
    assert!(matches!(closed.execution, ExecutionReport::Complete { .. }));
    assert!(
        closed
            .declaration
            .as_ref()
            .unwrap()
            .declaration
            .contains("extends flow.GenericParent<T>")
    );
    assert!(
        closed
            .declaration
            .as_ref()
            .unwrap()
            .generic_refusal
            .is_none()
    );
    assert!(closed.fields[0].generic_signature_projected);
    assert_eq!(
        closed.fields[0].declaration.as_deref(),
        Some("public T value")
    );
    assert!(closed.fields[1].generic_signature_projected);
    assert_eq!(
        closed.fields[1].declaration.as_deref(),
        Some("public java.util.List<T> nested")
    );
    let mut limits = task_budget(&[]).unwrap().limits().clone();
    limits.output_bytes = closed.usage.output_bytes - 1;
    let OperationOutcome::Performed(stopped) = engine
        .class_source(
            &[closed_app, platform],
            &closed_request,
            &mut Budget::new(limits),
        )
        .unwrap()
    else {
        panic!("the same class remains bound under the output limit");
    };
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        } | ExecutionReport::Failed {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        }
    ));
    assert!(
        !stopped
            .declaration
            .as_ref()
            .unwrap()
            .declaration
            .contains("GenericParent<T>")
    );
    assert!(
        stopped
            .fields
            .iter()
            .all(|field| !field.generic_signature_projected)
    );
    assert!(
        !stopped
            .text
            .contains("declared source types and physical consumers committed together")
    );
}

#[test]
fn declared_source_type_spelling_respects_lexical_type_variable_scope() {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let app = engine
        .open(
            ArtifactInput::bytes(jar(&[
                (b"flow/HeaderShadow.class", HEADER_SHADOW_CLASS),
                (b"flow/GenericParent.class", GENERIC_PARENT_CLASS),
            ])),
            &mut budget,
        )
        .unwrap();
    let platform = engine
        .open(ArtifactInput::bytes(jar(PLATFORM_CLASSES)), &mut budget)
        .unwrap();
    let request = class_request(&app, &platform, "flow/HeaderShadow");
    let OperationOutcome::Performed(report) = engine
        .class_source(&[app, platform], &request, &mut budget)
        .unwrap()
    else {
        panic!("the original legal source class resolves");
    };
    println!(
        "SHADOW_HEADER_REPORT={}",
        serde_json::to_string(&report).unwrap()
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(
        report
            .declaration
            .as_ref()
            .unwrap()
            .generic_refusal
            .is_some(),
        "the type variable flow captures the first identifier of flow.GenericParent"
    );
}

#[test]
fn engine_inherited_class_headers_and_field_consumers_commit_together() {
    // Explicit new Corretto 8 baseline, not a byte reconstruction of the deleted dev-v3 jars.
    let platform_bytes = jar(PLATFORM_CLASSES);
    let platform_child = jar(&[(
        b"PlatformChild.class",
        include_bytes!("fixtures/s2b-inherited-generics/classes/PlatformChild.class"),
    )]);
    let custom_child = jar(&[
        (
            b"CustomChild.class",
            include_bytes!("fixtures/s2b-inherited-generics/classes/CustomChild.class"),
        ),
        (
            b"Mid.class",
            include_bytes!("fixtures/s2b-inherited-generics/classes/Mid.class"),
        ),
        (
            b"Parent.class",
            include_bytes!("fixtures/s2b-inherited-generics/classes/Parent.class"),
        ),
    ]);
    for (class, bytes, parent) in [
        (
            "PlatformChild",
            platform_child,
            "java.util.ArrayList<java.lang.String>",
        ),
        ("CustomChild", custom_child, "Mid<java.lang.String>"),
    ] {
        let engine = Engine::new();
        let mut budget = task_budget(&[]).unwrap();
        let app = engine
            .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
            .unwrap();
        let boot = engine
            .open(ArtifactInput::bytes(platform_bytes.clone()), &mut budget)
            .unwrap();
        let boot_snapshot = boot.id().clone();
        let request = class_request(&app, &boot, class);
        let OperationOutcome::Performed(report) = engine
            .class_source(&[app, boot], &request, &mut budget)
            .unwrap()
        else {
            panic!("the development class resolves");
        };
        println!(
            "INHERITED_CLASS_BEGIN={class}\n{}\nINHERITED_CLASS_END",
            report.text
        );
        println!(
            "INHERITED_REPORT={}",
            serde_json::to_string(&report).unwrap()
        );
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{class}: {:?}",
            report.execution
        );
        let declaration = report.declaration.as_ref().unwrap();
        assert!(
            declaration.declaration.contains(parent),
            "{class}: {}",
            declaration.declaration
        );
        assert!(declaration.generic_refusal.is_none());
        for name in if class == "PlatformChild" {
            ["inheritedRead", "returnInherited"]
        } else {
            ["getInherited", "readInheritedField"]
        } {
            let method = report
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == name.as_bytes())
                .unwrap();
            let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
                panic!("a complete method report is retained");
            };
            let binding = body
                .artifact
                .binding()
                .expect("the actual selected-read report is bound");
            assert!(
                binding
                    .dependencies()
                    .iter()
                    .any(|dependency| dependency.loader.0 == "boot"
                        && dependency
                            .definition
                            .location
                            .entry()
                            .is_some_and(|entry| entry.origin.snapshot == boot_snapshot
                                && entry.raw_name.0 == b"java/lang/String.class")),
                "{class}.{name}: a Header reused across methods still binds its actual defining loader/definition"
            );
        }
        assert!(report.projection_inputs.member_texts.iter().all(|member| {
            member
                .emission
                .as_ref()
                .is_some_and(|emission| !emission.body.is_empty() && !emission.segments.is_empty())
        }));
        if class == "PlatformChild" {
            let names = report
                .fields
                .iter()
                .find(|field| field.item.name.raw().0 == b"names")
                .unwrap();
            assert!(names.generic_signature_projected);
            assert!(
                names
                    .declaration
                    .as_ref()
                    .unwrap()
                    .contains("java.util.List<java.lang.String>")
            );
            assert!(
                report
                    .methods
                    .iter()
                    .find(|method| method.item.name.raw().0 == b"listRead")
                    .unwrap()
                    .declaration
                    .as_ref()
                    .unwrap()
                    .contains("java.util.List<java.lang.String>")
            );
        } else {
            assert!(
                report
                    .methods
                    .iter()
                    .find(|method| method.item.name.raw().0 == b"getInherited")
                    .unwrap()
                    .declaration
                    .as_ref()
                    .unwrap()
                    .contains("java.util.List<java.lang.String>")
            );
            assert!(
                report
                    .methods
                    .iter()
                    .find(|method| method.item.name.raw().0 == b"echo")
                    .unwrap()
                    .declaration
                    .as_ref()
                    .unwrap()
                    .contains("java.util.List<java.lang.String>")
            );
        }
    }
}

#[test]
fn engine_commits_an_owned_generic_field_with_its_call_producer_and_read_consumer() {
    const MARKER: &str = "declared source types and physical consumers committed together";
    let engine = Engine::new();
    let app_bytes = jar(&[
        (b"flow/OwnedFieldCycle.class", OWNED_FIELD_CYCLE_CLASS),
        (b"flow/Base.class", BASE_CLASS),
        (b"identity/Foo.class", FOO_CLASS),
    ]);
    let platform_bytes = jar(PLATFORM_CLASSES);
    let mut open_budget = task_budget(&[]).expect("open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("app classes open");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("platform headers open");
    let request = class_request(&app, &platform, "flow/OwnedFieldCycle");
    let mut budget = task_budget(&[]).expect("recovery budget");
    let OperationOutcome::Performed(report) = engine
        .class_source(&[app.clone(), platform.clone()], &request, &mut budget)
        .expect("class-source request is valid")
    else {
        panic!("the fixture class resolves uniquely");
    };

    println!(
        "OWNED_CLASS_REPORT={}",
        serde_json::to_string(&report).unwrap()
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let values = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"values")
        .expect("the owned values field remains in its physical field row");
    assert!(values.generic_signature_projected);
    assert!(
        values
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("java.util.List<identity.Foo>"))
    );
    for (name, descriptor, opcode) in [
        (b"put".as_slice(), b"(Lflow/Base;)V".as_slice(), 0xb5),
        (b"get".as_slice(), b"()Ljava/util/List;".as_slice(), 0xb4),
    ] {
        let method = report
            .methods
            .iter()
            .find(|method| method.item.identity.name.0 == name)
            .expect("the physical writer/reader method is retained");
        assert!(
            method
                .declaration
                .as_deref()
                .is_some_and(|text| text.contains("identity.Foo")),
            "the member declaration carries the selected source type: {:?}",
            method.declaration
        );
        let body = match &method.outcome {
            ClassSourceOutcome::Recovered { report, .. } => report,
            other => panic!("the physical method body is recovered: {other:?}"),
        };
        assert_eq!(
            body.content,
            jarde_java::report::RecoveryContent::ContainsStatements
        );
        let bci =
            one_field_instruction_bci(&engine, OWNED_FIELD_CYCLE_CLASS, name, descriptor, opcode);
        assert!(
            !body.source_map.of_bci(bci).is_empty(),
            "original field-op BCI {bci} remains mapped"
        );
        let projected = report
            .projection_inputs
            .member_texts
            .iter()
            .find(|candidate| candidate.member == method.item.index)
            .expect("the committed member is an assembled projection input");
        assert!(report.text.contains(&projected.text));
        let emission = projected
            .emission
            .as_ref()
            .expect("the method body remains re-emittable");
        assert!(
            emission
                .segments
                .iter()
                .any(|segment| segment.bcis.contains(&bci)),
            "typed emission keeps the exact original field-op BCI {bci}"
        );
        assert!(projected.text.contains(MARKER));
    }
    assert_eq!(
        report.text.matches(MARKER).count(),
        2,
        "put/get commit with their physical consumers"
    );

    let mut stop_limits = budget.limits().clone();
    stop_limits.output_bytes = report.usage.output_bytes - 1;
    let mut stop_budget = Budget::new(stop_limits);
    let OperationOutcome::Performed(stopped) = engine
        .class_source(&[app.clone(), platform.clone()], &request, &mut stop_budget)
        .expect("the same request can stop during its final staged output")
    else {
        panic!("the root definition still resolves");
    };
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        } | ExecutionReport::Failed {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        }
    ));
    assert_eq!(stopped.text.matches(MARKER).count(), 0);
    assert!(
        !stopped
            .text
            .contains("declared field type and physical consumers committed together")
    );
    assert!(
        !stopped
            .fields
            .iter()
            .find(|field| field.item.name.raw().0 == b"values")
            .expect("the physical field survives the stop")
            .generic_signature_projected
    );

    // Keep the same compiled class bytes but omit the selected Foo definition. This is a real
    // dependency-resolution failure control, not a modified Signature or hand-built classfile.
    let incomplete_app_bytes = jar(&[
        (b"flow/OwnedFieldCycle.class", OWNED_FIELD_CYCLE_CLASS),
        (b"flow/Base.class", BASE_CLASS),
    ]);
    let mut incomplete_open_budget = task_budget(&[]).expect("incomplete app open budget");
    let incomplete_app = engine
        .open(
            ArtifactInput::bytes(incomplete_app_bytes),
            &mut incomplete_open_budget,
        )
        .expect("incomplete app snapshot opens");
    let incomplete_request = class_request(&incomplete_app, &platform, "flow/OwnedFieldCycle");
    let mut incomplete_budget = task_budget(&[]).expect("incomplete recovery budget");
    let OperationOutcome::Performed(incomplete) = engine
        .class_source(
            &[incomplete_app, platform],
            &incomplete_request,
            &mut incomplete_budget,
        )
        .expect("missing generic dependency is represented in the report")
    else {
        panic!("the root class still resolves uniquely");
    };
    assert!(matches!(
        incomplete.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        !incomplete
            .fields
            .iter()
            .find(|field| field.item.name.raw().0 == b"values")
            .expect("the physical field remains visible without its type dependency")
            .generic_signature_projected
    );
    assert_eq!(
        incomplete.text.matches(MARKER).count(),
        0,
        "the absent Foo definition prevents staged writer/read consumer admission"
    );
}

#[test]
#[ignore = "requires python3 and S2B_CORRETTO8_HOME pointing to the pinned Corretto 8.432.06.1 JDK"]
fn engine_inherited_generics_complete_classes_match_original_runtime() {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    let jdk = std::env::var_os("S2B_CORRETTO8_HOME").expect(
        "set S2B_CORRETTO8_HOME to the Corretto 8 JDK pinned in the fixture toolchain.json",
    );
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = repository.join("tests/fixtures/s2b-inherited-generics");
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after the epoch")
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-s2b-inherited-runtime-{}-{nonce}",
        std::process::id()
    )));
    fs::create_dir(&scratch.0).expect("create isolated runtime workspace");
    let recovered = scratch.0.join("recovered-sources");
    fs::create_dir(&recovered).expect("create recovered source directory");

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).unwrap();
    let app = engine
        .open(
            ArtifactInput::bytes(jar(&[
                (
                    b"PlatformChild.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/PlatformChild.class"),
                ),
                (
                    b"CustomChild.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/CustomChild.class"),
                ),
                (
                    b"Mid.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/Mid.class"),
                ),
                (
                    b"Parent.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/Parent.class"),
                ),
            ])),
            &mut open_budget,
        )
        .expect("frozen targets and original support classes open");
    let platform = engine
        .open(
            ArtifactInput::bytes(jar(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .expect("the same 13 frozen platform headers open");
    for class in ["CustomChild", "PlatformChild"] {
        let request = class_request(&app, &platform, class);
        let OperationOutcome::Performed(report) = engine
            .class_source(
                &[app.clone(), platform.clone()],
                &request,
                &mut task_budget(&[]).unwrap(),
            )
            .expect("public Engine class-source request succeeds")
        else {
            panic!("{class} resolves uniquely");
        };
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{class}: {:?}",
            report.execution
        );
        assert!(!report.text.contains("@bytecode"), "{}", report.text);
        for method in &report.methods {
            let ClassSourceOutcome::Recovered {
                report: body,
                analysis,
            } = &method.outcome
            else {
                panic!(
                    "{class} contains an unrecovered method: {:?}",
                    method.outcome
                );
            };
            assert!(matches!(
                analysis.execution,
                ExecutionReport::Complete { .. }
            ));
            assert!(matches!(body.execution, ExecutionReport::Complete { .. }));
            assert_eq!(body.quality, Quality::Structured, "{}", body.text);
            assert!(
                body.fallbacks.is_empty(),
                "{}: {:?}",
                body.text,
                body.fallbacks
            );
        }
        fs::write(recovered.join(format!("{class}.java")), &report.text)
            .expect("write the complete Engine report.text unchanged");
    }

    // The generator checks the compiler pins, builds/runs the original baseline, then compiles
    // both unchanged recovered targets with only Parent/Mid support. It separately compiles
    // Driver against that recovered class set and executes without original target fallback.
    let result = Command::new("python3")
        .arg(fixture.join("generate.py"))
        .arg("--jdk")
        .arg(jdk)
        .arg("--repo")
        .arg(repository)
        .arg("--output")
        .arg(scratch.0.join("validation"))
        .arg("--recovered-sources")
        .arg(&recovered)
        .output()
        .expect("python3 runs the pinned fixture validation generator");
    assert!(
        result.status.success(),
        "full-class runtime validation failed: {}\nstdout:\n{}\nstderr:\n{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    println!("{}", String::from_utf8_lossy(&result.stdout));
    println!(
        "S2B_RECOVERED_RUNTIME={}",
        fs::read_to_string(scratch.0.join("validation/recovered-validation.json"))
            .expect("generator records recovered full-class runtime evidence")
    );
}

#[test]
fn engine_constructor_only_mid_closes_declared_header_and_prologue_atomically() {
    const MID: &[u8] = include_bytes!("fixtures/s2b-inherited-generics/classes/Mid.class");
    const PARENT: &[u8] = include_bytes!("fixtures/s2b-inherited-generics/classes/Parent.class");
    const MARKER: &str = "declared source types and physical consumers committed together";
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).unwrap();
    let app = engine
        .open(
            ArtifactInput::bytes(jar(&[(b"Mid.class", MID), (b"Parent.class", PARENT)])),
            &mut open_budget,
        )
        .unwrap();
    let platform = engine
        .open(
            ArtifactInput::bytes(jar(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .unwrap();
    let request = class_request(&app, &platform, "Mid");
    let super_bci = one_field_instruction_bci(&engine, MID, b"<init>", b"()V", 0xb7);
    let without_parent = engine
        .open(
            ArtifactInput::bytes(jar(&[(b"Mid.class", MID)])),
            &mut open_budget,
        )
        .unwrap();
    let without_list = engine
        .open(
            ArtifactInput::bytes(jar(&PLATFORM_CLASSES
                .iter()
                .copied()
                .filter(|(name, _)| *name != b"java/util/List.class")
                .collect::<Vec<_>>())),
            &mut open_budget,
        )
        .unwrap();
    let mut first_text = None;
    for (source_map_requested, evidence) in [
        (false, RecoveryEvidenceRequest::essential()),
        (true, RecoveryEvidenceRequest::all()),
    ] {
        let OperationOutcome::Performed(report) = engine
            .class_source_with_evidence(
                &[app.clone(), platform.clone()],
                &request,
                &evidence,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("constructor-only Mid resolves uniquely");
        };
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
        let declaration = report.declaration.as_ref().unwrap();
        assert!(
            declaration.generic_refusal.is_none(),
            "{:?}",
            declaration.generic_refusal
        );
        assert!(
            declaration
                .declaration
                .contains("extends Parent<java.util.List<X>>"),
            "{}",
            declaration.declaration
        );
        assert!(declaration.declaration.contains("class Mid<X"));
        assert_eq!(
            report.methods.len(),
            1,
            "the frozen Mid has only its constructor"
        );
        let constructor = &report.methods[0];
        assert_eq!(constructor.item.name.raw().0, b"<init>");
        let ClassSourceOutcome::Recovered {
            report: body,
            analysis,
        } = &constructor.outcome
        else {
            panic!("Mid's physical constructor is recovered");
        };
        assert!(matches!(
            analysis.execution,
            ExecutionReport::Complete { .. }
        ));
        assert!(matches!(body.execution, ExecutionReport::Complete { .. }));
        assert_eq!(body.quality, Quality::Structured);
        assert!(body.fallbacks.is_empty());
        if source_map_requested {
            assert!(!body.source_map.of_bci(super_bci).is_empty());
        } else {
            assert!(
                body.source_map.is_empty(),
                "essential evidence omits the public SourceMap"
            );
        }
        let projected = report
            .projection_inputs
            .member_texts
            .iter()
            .find(|member| member.member == constructor.item.index)
            .expect("the constructor joins the declared-header transaction");
        let emission = projected
            .emission
            .as_ref()
            .expect("the constructor remains re-emittable");
        assert!(!emission.body.is_empty());
        assert!(
            emission
                .segments
                .iter()
                .any(|segment| segment.bcis.contains(&super_bci))
        );
        assert!(projected.text.contains("super();"));
        assert_eq!(report.text.matches(MARKER).count(), 1);
        if let Some(first) = &first_text {
            assert_eq!(
                &report.text, first,
                "optional evidence does not change source admission"
            );
        } else {
            first_text = Some(report.text.clone());
        }

        // Find the cohort's observed OutputBytes admission boundary, rather than assuming
        // the final request total is the cohort commit. Later work may stop after both parts
        // have committed, and must preserve that complete prefix.
        let final_output = report.usage.output_bytes;
        let probe_cut = |limit: u64| -> (bool, bool) {
            let mut limits = task_budget(&[]).unwrap().limits().clone();
            limits.output_bytes = limit;
            let outcome = engine.class_source_with_evidence(
                &[app.clone(), platform.clone()],
                &request,
                &evidence,
                &mut Budget::new(limits),
            );
            let probe = match outcome {
                Ok(OperationOutcome::Performed(probe)) => probe,
                Err(Error::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                    ..
                }) => {
                    return (false, false);
                }
                Ok(OperationOutcome::Incomplete(candidates)) => {
                    assert!(matches!(
                        candidates.execution,
                        ExecutionReport::Partial {
                            reason: TerminationReason::BudgetExceeded {
                                dimension: BudgetDimension::OutputBytes
                            },
                            ..
                        } | ExecutionReport::Failed {
                            reason: TerminationReason::BudgetExceeded {
                                dimension: BudgetDimension::OutputBytes
                            },
                            ..
                        }
                    ));
                    return (false, false);
                }
                other => panic!("unexpected Mid outcome at OutputBytes={limit}: {other:?}"),
            };
            let complete = matches!(probe.execution, ExecutionReport::Complete { .. });
            assert!(
                complete
                    || matches!(
                        probe.execution,
                        ExecutionReport::Partial {
                            reason: TerminationReason::BudgetExceeded {
                                dimension: BudgetDimension::OutputBytes
                            },
                            ..
                        } | ExecutionReport::Failed {
                            reason: TerminationReason::BudgetExceeded {
                                dimension: BudgetDimension::OutputBytes
                            },
                            ..
                        }
                    )
            );
            let header_committed = probe
                .declaration
                .as_ref()
                .is_some_and(|declaration| declaration.declaration.contains("extends Parent<"));
            let constructor = probe
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == b"<init>");
            let constructor_committed =
                constructor.is_some_and(|method| method.text.contains(MARKER));
            let projected = probe
                .projection_inputs
                .member_texts
                .iter()
                .find(|member| member.text.contains(MARKER));
            assert_eq!(
                header_committed, constructor_committed,
                "header/prologue split at OutputBytes={limit}"
            );
            assert_eq!(
                header_committed,
                projected.is_some(),
                "header/emission split at OutputBytes={limit}"
            );
            assert_eq!(
                header_committed,
                probe.text.contains("extends Parent<java.util.List<X>>")
            );
            assert_eq!(
                probe.text.matches(MARKER).count(),
                usize::from(header_committed)
            );
            if header_committed {
                let declaration = probe.declaration.as_ref().unwrap();
                assert!(declaration.generic_refusal.is_none());
                assert!(declaration.declaration.contains("class Mid<X"));
                let constructor = constructor.unwrap();
                let projected = projected.unwrap();
                assert_eq!(projected.member, constructor.item.index);
                assert_eq!(projected.text, constructor.text);
                let emission = projected
                    .emission
                    .as_ref()
                    .expect("committed prologue retains its emission");
                assert!(!emission.body.is_empty());
                assert!(
                    emission
                        .segments
                        .iter()
                        .any(|segment| segment.bcis.contains(&super_bci))
                );
                assert!(projected.text.contains("super();"));
            }
            (header_committed, complete)
        };
        assert_eq!(
            probe_cut(final_output),
            (true, true),
            "the observed full budget completes"
        );
        assert_eq!(
            probe_cut(0),
            (false, false),
            "zero output cannot publish the cohort"
        );
        let mut before = 0;
        let mut admitted = final_output;
        while admitted - before > 1 {
            let limit = before + (admitted - before) / 2;
            if probe_cut(limit).0 {
                admitted = limit;
            } else {
                before = limit;
            }
        }
        assert_eq!(admitted, before + 1);
        assert_eq!(
            probe_cut(before),
            (false, false),
            "the adjacent pre-commit cut publishes neither part"
        );
        assert!(
            probe_cut(admitted).0,
            "the adjacent admitted cut publishes both parts"
        );
        let (_, complete) = probe_cut(final_output.checked_sub(1).unwrap());
        assert!(
            !complete,
            "N-1 stops, but may retain a previously committed whole cohort"
        );

        for (missing, app, platform) in [
            ("Parent", &without_parent, &platform),
            ("List", &app, &without_list),
        ] {
            let request = class_request(app, platform, "Mid");
            let OperationOutcome::Performed(incomplete) = engine
                .class_source_with_evidence(
                    &[app.clone(), platform.clone()],
                    &request,
                    &evidence,
                    &mut task_budget(&[]).unwrap(),
                )
                .unwrap()
            else {
                panic!("Mid resolves without the {missing} dependency");
            };
            assert!(matches!(
                incomplete.execution,
                ExecutionReport::Complete { .. }
            ));
            let declaration = incomplete.declaration.as_ref().unwrap();
            assert!(declaration.generic_refusal.is_some(), "missing {missing}");
            assert!(
                declaration.declaration.contains("class Mid extends Parent"),
                "missing {missing}: {}",
                declaration.declaration
            );
            assert!(!declaration.declaration.contains("Parent<"));
            assert_eq!(
                incomplete.text.matches(MARKER).count(),
                0,
                "missing {missing}"
            );
            assert!(
                incomplete
                    .projection_inputs
                    .member_texts
                    .iter()
                    .all(|member| !member.text.contains(MARKER))
            );
        }
    }
}

/// A late-refused class header leaves the class raw, so no ordinary method `Signature` may
/// project `H<Value>`: the current class has no published type parameter to apply. Arrays,
/// nested arguments and wildcard bounds are part of the same application, while another class's
/// arguments and a raw `H` still project. A published header keeps its self-applying method.
#[test]
fn ordinary_signature_does_not_apply_the_current_class_without_a_published_header() {
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-s2b-self-application-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos()
    )));
    let sources = scratch.0.join("src");
    let classes = scratch.0.join("classes");
    std::fs::create_dir_all(&sources).expect("the source directory is created");
    std::fs::create_dir_all(&classes).expect("the class directory is created");
    for (name, text) in [
        (
            "Parent.java",
            "package flow;\n\npublic class Parent<T> implements java.io.Serializable {\n    public Parent() {}\n}\n",
        ),
        ("Value.java", "package flow;\n\npublic class Value {}\n"),
        (
            "TypeTag.java",
            "package flow;\n\nimport java.lang.annotation.ElementType;\nimport java.lang.annotation.Retention;\nimport java.lang.annotation.RetentionPolicy;\nimport java.lang.annotation.Target;\n\n@Target(ElementType.TYPE_USE)\n@Retention(RetentionPolicy.RUNTIME)\n@interface TypeTag {}\n",
        ),
        (
            "H.java",
            "package flow;\n\npublic class H<T> extends Parent<T> {\n    public @TypeTag T blocked;\n\n    public static H<Value> identity(H<Value> x) {\n        return x;\n    }\n\n    public static H<Value>[] array(H<Value>[] x) {\n        return x;\n    }\n\n    public static java.util.List<H<Value>> nested(java.util.List<H<Value>> x) {\n        return x;\n    }\n\n    public static H<? extends Value> wildcard(H<? extends Value> x) {\n        return x;\n    }\n\n    public static java.util.List<String> other(java.util.List<String> x) {\n        return x;\n    }\n\n    public static H raw(H x) {\n        return x;\n    }\n\n    public H() {\n        super();\n    }\n}\n",
        ),
        (
            "Published.java",
            "package flow;\n\npublic class Published<T> extends Parent<T> {\n    public T value;\n\n    public static Published<Value> self(Published<Value> x) {\n        return x;\n    }\n\n    public Published() {\n        super();\n    }\n}\n",
        ),
    ] {
        std::fs::write(sources.join(name), text).expect("the source is written");
    }
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&classes)
        .arg(sources.join("Parent.java"))
        .arg(sources.join("Value.java"))
        .arg(sources.join("TypeTag.java"))
        .arg(sources.join("H.java"))
        .arg(sources.join("Published.java"))
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "javac failed\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let compiled_classes: Vec<(Vec<u8>, Vec<u8>)> = [
        "flow/Parent.class",
        "flow/Value.class",
        "flow/TypeTag.class",
        "flow/H.class",
        "flow/Published.class",
    ]
    .into_iter()
    .map(|name| {
        (
            name.as_bytes().to_vec(),
            std::fs::read(classes.join(name)).expect("the compiled class exists"),
        )
    })
    .collect();
    let mut entries: Vec<(&[u8], &[u8])> = PLATFORM_CLASSES.to_vec();
    entries.extend(
        compiled_classes
            .iter()
            .map(|(name, bytes)| (name.as_slice(), bytes.as_slice())),
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(jar(&entries)), &mut open_budget)
        .expect("the application fixture opens");
    let platform = engine
        .open(
            ArtifactInput::bytes(jar(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .expect("the frozen platform fixture opens");
    let request = class_request(&app, &platform, "flow/H");
    let OperationOutcome::Performed(report) = engine
        .class_source(
            &[app.clone(), platform.clone()],
            &request,
            &mut task_budget(&[]).expect("default class-source budget"),
        )
        .expect("the H class-source request is valid")
    else {
        panic!("the compiled class resolves uniquely")
    };
    println!(
        "SELF_APPLICATION_REPORT={}",
        serde_json::to_string(&report).unwrap()
    );
    assert!(
        report.text.contains("class H extends flow.Parent"),
        "the refused class header stays raw: {}",
        report.text
    );
    assert!(
        !report.text.contains("class H<T> extends"),
        "no class type parameter is published: {}",
        report.text
    );
    for erased in [
        "public static flow.H identity(flow.H x)",
        "public static flow.H[] array(flow.H[] x)",
        "public static java.util.List nested(java.util.List x)",
        "public static flow.H wildcard(flow.H x)",
    ] {
        assert!(
            report.text.contains(erased),
            "the self-applying method keeps its erased declaration `{erased}`: {}",
            report.text
        );
    }
    for projected in [
        "public static java.util.List<java.lang.String> other(java.util.List<java.lang.String> x)",
        "public static flow.H raw(flow.H x)",
    ] {
        assert!(
            report.text.contains(projected),
            "a method with no current-class application still projects `{projected}`: {}",
            report.text
        );
    }
    assert!(
        !report.text.contains("H<Value>") && !report.text.contains("H<? extends Value>"),
        "the raw class H is not applied with type arguments: {}",
        report.text
    );
    assert_eq!(
        report
            .text
            .matches("unsupported (ordinary_generic_source_unproved): current class type application does not match the published class header")
            .count(),
        4,
        "every self-applying parameter, result, array element, nested argument and wildcard bound refuses: {}",
        report.text
    );

    let published_request = class_request(&app, &platform, "flow/Published");
    let OperationOutcome::Performed(published) = engine
        .class_source(
            &[app.clone(), platform.clone()],
            &published_request,
            &mut task_budget(&[]).expect("default published-header budget"),
        )
        .expect("the Published class-source request is valid")
    else {
        panic!("the compiled control class resolves uniquely")
    };
    println!(
        "PUBLISHED_HEADER_REPORT={}",
        serde_json::to_string(&published).unwrap()
    );
    assert!(
        published
            .text
            .contains("class Published<T extends java.lang.Object> extends flow.Parent<T>"),
        "the control class publishes its generic header: {}",
        published.text
    );
    assert!(
        published.text.contains(
            "public static flow.Published<flow.Value> self(flow.Published<flow.Value> x)"
        ),
        "a published header keeps the self-applying method: {}",
        published.text
    );
    assert!(
        !published
            .text
            .contains("generic Signature projection refused for `self("),
        "the control method commits without the refusal: {}",
        published.text
    );
}

#[test]
#[ignore = "requires python3 and S2B_CORRETTO8_HOME pointing to the pinned Corretto 8.432.06.1 JDK"]
fn engine_inherited_generics_complete_family_matches_original_runtime() {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    let jdk = std::env::var_os("S2B_CORRETTO8_HOME").expect(
        "set S2B_CORRETTO8_HOME to the Corretto 8 JDK pinned in the fixture toolchain.json",
    );
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = repository.join("tests/fixtures/s2b-inherited-generics");
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after the epoch")
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-s2b-inherited-family-runtime-{}-{nonce}",
        std::process::id()
    )));
    fs::create_dir(&scratch.0).expect("create isolated runtime workspace");
    let recovered = scratch.0.join("recovered-sources");
    fs::create_dir(&recovered).expect("create recovered source directory");

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).unwrap();
    let app = engine
        .open(
            ArtifactInput::bytes(jar(&[
                (
                    b"PlatformChild.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/PlatformChild.class"),
                ),
                (
                    b"CustomChild.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/CustomChild.class"),
                ),
                (
                    b"Mid.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/Mid.class"),
                ),
                (
                    b"Parent.class",
                    include_bytes!("fixtures/s2b-inherited-generics/classes/Parent.class"),
                ),
            ])),
            &mut open_budget,
        )
        .expect("frozen targets and original support classes open");
    let platform = engine
        .open(
            ArtifactInput::bytes(jar(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .expect("the same 13 frozen platform headers open");
    for class in ["Parent", "Mid", "CustomChild", "PlatformChild"] {
        let request = class_request(&app, &platform, class);
        let OperationOutcome::Performed(report) = engine
            .class_source(
                &[app.clone(), platform.clone()],
                &request,
                &mut task_budget(&[]).unwrap(),
            )
            .expect("public Engine class-source request succeeds")
        else {
            panic!("{class} resolves uniquely");
        };
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{class}: {:?}",
            report.execution
        );
        let declaration = report.declaration.as_ref().unwrap();
        assert!(
            declaration.generic_refusal.is_none(),
            "{class}: {:?}",
            declaration.generic_refusal
        );
        let required = match class {
            "Parent" => "class Parent<T",
            "Mid" => "extends Parent<java.util.List<X>>",
            "CustomChild" => "extends Mid<java.lang.String>",
            "PlatformChild" => "extends java.util.ArrayList<java.lang.String>",
            _ => unreachable!(),
        };
        assert!(
            declaration.declaration.contains(required),
            "{class}: {}",
            declaration.declaration
        );
        if class == "Parent" {
            let field = report
                .fields
                .iter()
                .find(|field| field.item.name.raw().0 == b"field")
                .unwrap();
            assert!(field.generic_signature_projected);
            assert_eq!(field.declaration.as_deref(), Some("public T field"));
            for (name, required) in [("get", " T get("), ("set", "void set(T ")] {
                let method = report
                    .methods
                    .iter()
                    .find(|method| method.item.name.raw().0 == name.as_bytes())
                    .unwrap();
                assert!(
                    method.declaration.as_ref().unwrap().contains(required),
                    "Parent.{name}: {:?}",
                    method.declaration
                );
            }
        }
        assert!(!report.text.contains("@bytecode"), "{}", report.text);
        for method in &report.methods {
            let ClassSourceOutcome::Recovered {
                report: body,
                analysis,
            } = &method.outcome
            else {
                panic!(
                    "{class} contains an unrecovered method: {:?}",
                    method.outcome
                );
            };
            assert!(matches!(
                analysis.execution,
                ExecutionReport::Complete { .. }
            ));
            assert!(matches!(body.execution, ExecutionReport::Complete { .. }));
            assert_eq!(body.quality, Quality::Structured, "{}", body.text);
            assert!(
                body.fallbacks.is_empty(),
                "{}: {:?}",
                body.text,
                body.fallbacks
            );
        }
        fs::write(recovered.join(format!("{class}.java")), &report.text)
            .expect("write the complete Engine report.text unchanged");
    }

    // Compile all four complete Engine outputs together on an initially empty classpath.
    // No original Parent/Mid or target classes are copied into the recovered class set.
    // Driver is then compiled and executed against that recovered family alone.
    let result = Command::new("python3")
        .arg(fixture.join("generate.py"))
        .arg("--jdk")
        .arg(jdk)
        .arg("--repo")
        .arg(repository)
        .arg("--output")
        .arg(scratch.0.join("validation"))
        .arg("--recover-support-classes")
        .arg("--recovered-sources")
        .arg(&recovered)
        .output()
        .expect("python3 runs the pinned fixture validation generator");
    assert!(
        result.status.success(),
        "full-class runtime validation failed: {}\nstdout:\n{}\nstderr:\n{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    println!("{}", String::from_utf8_lossy(&result.stdout));
    println!(
        "S2B_RECOVERED_FAMILY_RUNTIME={}",
        fs::read_to_string(scratch.0.join("validation/recovered-validation.json"))
            .expect("generator records recovered full-class runtime evidence")
    );
}

#[test]
fn external_invokestatic_isolation_recovers_generic_array_fill_and_refuses_counterexamples() {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn patch_utf8(class_bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
        let cp_count = u16::from_be_bytes([class_bytes[8], class_bytes[9]]);
        let mut out = Vec::with_capacity(class_bytes.len() + to.len());
        out.extend_from_slice(&class_bytes[..10]);
        let mut pos = 10usize;
        let mut index = 1u16;
        let mut replaced = 0usize;
        while index < cp_count {
            let tag = class_bytes[pos];
            out.push(tag);
            pos += 1;
            match tag {
                1 => {
                    let len = u16::from_be_bytes([class_bytes[pos], class_bytes[pos + 1]]) as usize;
                    pos += 2;
                    let value = &class_bytes[pos..pos + len];
                    pos += len;
                    if value == from {
                        out.extend_from_slice(&(u16::try_from(to.len()).unwrap()).to_be_bytes());
                        out.extend_from_slice(to);
                        replaced += 1;
                    } else {
                        out.extend_from_slice(&(len as u16).to_be_bytes());
                        out.extend_from_slice(value);
                    }
                }
                7 | 8 | 16 | 19 | 20 => {
                    out.extend_from_slice(&class_bytes[pos..pos + 2]);
                    pos += 2;
                }
                15 => {
                    out.extend_from_slice(&class_bytes[pos..pos + 3]);
                    pos += 3;
                }
                3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                    out.extend_from_slice(&class_bytes[pos..pos + 4]);
                    pos += 4;
                }
                5 | 6 => {
                    out.extend_from_slice(&class_bytes[pos..pos + 8]);
                    pos += 8;
                    index += 1;
                }
                other => panic!("unexpected CP tag {other}"),
            }
            index += 1;
        }
        assert!(replaced > 0, "expected utf8 entry to exist");
        out.extend_from_slice(&class_bytes[pos..]);
        out
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-t1-invokestatic-isolation-{}-{nonce}",
        std::process::id()
    )));
    let src_dir = scratch.0.join("src");
    let cls_dir = scratch.0.join("classes");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();

    let sources: &[(&str, &str)] = &[
        (
            "FinalFill.java",
            r#"package flow;
import java.util.Arrays;
public final class FinalFill {
    private FinalFill() {}
    public static byte[] fill(byte[] a, byte val) {
        Arrays.fill(a, val);
        return a;
    }
    public static int[] fill(int[] a, int val) {
        Arrays.fill(a, val);
        return a;
    }
    public static <T> T[] fill(T[] a, T val) {
        Arrays.fill(a, val);
        return a;
    }
}
"#,
        ),
        (
            "OpenFill.java",
            r#"package flow;
import java.util.Arrays;
public class OpenFill {
    public static int[] fill(int[] a, int val) {
        Arrays.fill(a, val);
        return a;
    }
    public static <T> T[] fill(T[] a, T val) {
        Arrays.fill(a, val);
        return a;
    }
}
"#,
        ),
        (
            "UseFill.java",
            r#"package flow;
public class UseFill {
    public static void main(String[] args) {
        String[] s1 = FinalFill.fill(new String[2], "a");
        int[] i1 = FinalFill.fill(new int[2], 7);
        String[] s2 = OpenFill.fill(new String[2], "b");
        int[] i2 = OpenFill.fill(new int[2], 9);
        System.out.println(s1[0] + s1[1] + "," + i1[0] + i1[1] + "," + s2[0] + s2[1] + "," + i2[0] + i2[1]);
    }
}
"#,
        ),
        (
            "Sub.java",
            r#"package flow;
public class Sub {
    public static int[] fill(int[] a, int val) { return a; }
}
"#,
        ),
        (
            "BasePrivateCtor.java",
            r#"package flow;
import java.util.Arrays;
public class BasePrivateCtor {
    private BasePrivateCtor() {}
    public static int[] fill(int[] a, int val) {
        return Sub.fill(a, val);
    }
    public static <T> T[] fill(T[] a, T val) {
        Arrays.fill(a, val);
        return a;
    }
}
"#,
        ),
        (
            "FakeHelper.java",
            r#"package flow;
public class FakeHelper {
    public static int[] fill(int[] a, int val) { return a; }
    public int[] instFill(int[] a, int val) { return a; }
}
"#,
        ),
        (
            "NonFinalForeignCalls.java",
            r#"package flow;
import java.util.Arrays;
public class NonFinalForeignCalls {
    public static int[] fill(int[] a, int val) {
        return FakeHelper.fill(a, val);
    }
    public static <T> T[] fill(T[] a, T val) {
        Arrays.fill(a, val);
        return a;
    }
}
"#,
        ),
        (
            "FinalVirtualForeign.java",
            r#"package flow;
import java.util.Arrays;
public final class FinalVirtualForeign {
    public static int[] instFill(FakeHelper h, int[] a, int val) {
        return h.instFill(a, val);
    }
    public static <T> T[] instFill(T[] a, T val) {
        Arrays.fill(a, val);
        return a;
    }
}
"#,
        ),
        (
            "InterfaceFill.java",
            r#"package flow;
import java.util.Arrays;
public interface InterfaceFill {
    public static int[] fill(int[] a, int val) {
        return FakeHelper.fill(a, val);
    }
    public static <T> T[] fill(T[] a, T val) {
        Arrays.fill(a, val);
        return a;
    }
}
"#,
        ),
    ];

    let mut paths = Vec::new();
    for (name, content) in sources {
        let path = src_dir.join(name);
        fs::write(&path, content).unwrap();
        paths.push(path);
    }
    let cc = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&cls_dir)
        .args(&paths)
        .output()
        .expect("javac runs");
    assert!(
        cc.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );

    let orig_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&cls_dir)
        .arg("flow.UseFill")
        .output()
        .expect("java runs");
    assert!(orig_run.status.success());
    let orig_stdout = String::from_utf8(orig_run.stdout).unwrap();
    assert_eq!(orig_stdout.trim(), "aa,77,bb,99");

    // Deliberately omit `java/util/Arrays.class`, `flow/Sub.class`, and `flow/FakeHelper.class`
    // so every foreign `invokestatic` / `invokevirtual` target is unresolved.
    let final_fill_bytes = fs::read(cls_dir.join("flow/FinalFill.class")).unwrap();
    let open_fill_bytes = fs::read(cls_dir.join("flow/OpenFill.class")).unwrap();
    let base_private_bytes = fs::read(cls_dir.join("flow/BasePrivateCtor.class")).unwrap();
    let non_final_foreign_bytes =
        fs::read(cls_dir.join("flow/NonFinalForeignCalls.class")).unwrap();
    let final_virtual_bytes = fs::read(cls_dir.join("flow/FinalVirtualForeign.class")).unwrap();
    let interface_fill_bytes = fs::read(cls_dir.join("flow/InterfaceFill.class")).unwrap();

    // Synthesize `java/fake/OpenFill` (a non-final class inside `java/*` calling `java/util/Arrays.fill`)
    // and `javax/fake/Helper` / `jdk/fake/Helper` callers from compiled bytecode.
    let java_pkg_open_fill = patch_utf8(&open_fill_bytes, b"flow/OpenFill", b"java/fake/OpenFill");
    let javax_caller = patch_utf8(
        &non_final_foreign_bytes,
        b"flow/FakeHelper",
        b"javax/fake/Helper",
    );
    let jdk_caller = patch_utf8(
        &non_final_foreign_bytes,
        b"flow/FakeHelper",
        b"jdk/fake/Helper",
    );

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).unwrap();
    let platform = engine
        .open(
            ArtifactInput::bytes(jar(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .unwrap();

    let recover = |entries: &[(&[u8], &[u8])], class_name: &str| -> String {
        let mut b = task_budget(&[]).unwrap();
        let app = engine
            .open(ArtifactInput::bytes(jar(entries)), &mut b)
            .unwrap();
        let req = class_request(&app, &platform, class_name);
        let OperationOutcome::Performed(report) = engine
            .class_source(
                &[app.clone(), platform.clone()],
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("expected performed class_source for {class_name}");
        };
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{class_name}: {:?}",
            report.execution
        );
        report.text
    };

    // Positives: `final` class and non-final non-`java/*` class calling unresolved `java/util/Arrays.fill`.
    let final_fill_src = recover(
        &[(b"flow/FinalFill.class", &final_fill_bytes)],
        "flow/FinalFill",
    );
    assert!(
        final_fill_src
            .contains("public static <T extends java.lang.Object> T[] fill(T[] a, T val)"),
        "final class must recover <T> T[] fill(T[], T):\n{final_fill_src}"
    );
    let open_fill_src = recover(
        &[(b"flow/OpenFill.class", &open_fill_bytes)],
        "flow/OpenFill",
    );
    assert!(
        open_fill_src.contains("public static <T extends java.lang.Object> T[] fill(T[] a, T val)"),
        "non-final class calling java/util/Arrays.fill must recover <T> T[] fill(T[], T):\n{open_fill_src}"
    );
    let interface_fill_src = recover(
        &[(b"flow/InterfaceFill.class", &interface_fill_bytes)],
        "flow/InterfaceFill",
    );
    assert!(
        interface_fill_src
            .contains("public static <T extends java.lang.Object> T[] fill(T[] a, T val)"),
        "interface calling unresolved foreign invokestatic must recover <T> T[] fill(T[], T):\n{interface_fill_src}"
    );

    // Recompile recovered `FinalFill` + `OpenFill` alongside external caller `UseFill.java` and run!
    let recomp_src = scratch.0.join("recomp_src/flow");
    let recomp_cls = scratch.0.join("recomp_cls");
    fs::create_dir_all(&recomp_src).unwrap();
    fs::create_dir_all(&recomp_cls).unwrap();
    fs::write(recomp_src.join("FinalFill.java"), &final_fill_src).unwrap();
    fs::write(recomp_src.join("OpenFill.java"), &open_fill_src).unwrap();
    fs::write(recomp_src.join("UseFill.java"), sources[2].1).unwrap();
    let cc2 = Command::new("javac")
        .args(["--release", "8", "-d"])
        .arg(&recomp_cls)
        .arg(recomp_src.join("FinalFill.java"))
        .arg(recomp_src.join("OpenFill.java"))
        .arg(recomp_src.join("UseFill.java"))
        .output()
        .expect("javac recomp");
    assert!(
        cc2.status.success(),
        "external caller UseFill failed to compile against recovered FinalFill/OpenFill:\n{}\n--- FinalFill ---\n{final_fill_src}\n--- OpenFill ---\n{open_fill_src}",
        String::from_utf8_lossy(&cc2.stderr)
    );
    let recomp_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&recomp_cls)
        .arg("flow.UseFill")
        .output()
        .expect("java recomp");
    assert!(recomp_run.status.success());
    assert_eq!(String::from_utf8(recomp_run.stdout).unwrap(), orig_stdout);

    // Counterexample 1: non-final class with private constructor calling unresolved `Sub.fill`.
    let base_priv_src = recover(
        &[(b"flow/BasePrivateCtor.class", &base_private_bytes)],
        "flow/BasePrivateCtor",
    );
    assert!(
        !base_priv_src.contains("T[] fill("),
        "non-final private-ctor class calling unresolved Sub.fill must stay refused:\n{base_priv_src}"
    );

    // Counterexample 2: non-final `java/*` class calling unresolved `java/util/Arrays.fill`.
    let java_pkg_src = recover(
        &[(b"java/fake/OpenFill.class", &java_pkg_open_fill)],
        "java/fake/OpenFill",
    );
    assert!(
        !java_pkg_src.contains("T[] fill("),
        "non-final java/* class calling unresolved java/* static method must stay refused:\n{java_pkg_src}"
    );

    // Counterexample 3: non-final class calling unresolved `javax/*` and `jdk/*`.
    let javax_src = recover(
        &[(b"flow/NonFinalForeignCalls.class", &javax_caller)],
        "flow/NonFinalForeignCalls",
    );
    assert!(
        !javax_src.contains("T[] fill("),
        "non-final class calling unresolved javax/* must stay refused:\n{javax_src}"
    );
    let jdk_src = recover(
        &[(b"flow/NonFinalForeignCalls.class", &jdk_caller)],
        "flow/NonFinalForeignCalls",
    );
    assert!(
        !jdk_src.contains("T[] fill("),
        "non-final class calling unresolved jdk/* must stay refused:\n{jdk_src}"
    );

    // Counterexample 4: `final` class calling unresolved `invokevirtual` (not `invokestatic`).
    let final_virt_src = recover(
        &[(b"flow/FinalVirtualForeign.class", &final_virtual_bytes)],
        "flow/FinalVirtualForeign",
    );
    assert!(
        !final_virt_src.contains("T[] instFill("),
        "final class calling unresolved invokevirtual must stay refused:\n{final_virt_src}"
    );
}

/// Extract a self-contained boot JDK JAR from the host JDK by loading the requested seed classes
/// and their transitive superclass/interface closure via `ClassLoader.getSystemResourceAsStream`.
fn host_boot_jdk_jar(scratch: &std::path::Path, seed_classes: &[&str]) -> Vec<u8> {
    use std::fs;
    use std::process::Command;

    let tool_dir = scratch.join("boot-extractor");
    fs::create_dir_all(&tool_dir).unwrap();
    let extractor_src = r#"import java.io.*;
import java.util.*;
import java.util.zip.*;

public class BootExtract {
    public static void main(String[] args) throws Exception {
        String outJar = args[0];
        Deque<Class<?>> queue = new ArrayDeque<>();
        Set<String> seen = new LinkedHashSet<>();
        for (int i = 1; i < args.length; i++) {
            queue.add(Class.forName(args[i].replace('/', '.'), false, null));
        }
        while (!queue.isEmpty()) {
            Class<?> c = queue.removeFirst();
            if (c == null || c.isPrimitive() || c.isArray()) continue;
            String internal = c.getName().replace('.', '/');
            if (!seen.add(internal)) continue;
            if (c.getSuperclass() != null) queue.add(c.getSuperclass());
            for (Class<?> iface : c.getInterfaces()) queue.add(iface);
            if (c.getEnclosingClass() != null) queue.add(c.getEnclosingClass());
        }
        try (ZipOutputStream z = new ZipOutputStream(new FileOutputStream(outJar))) {
            z.setLevel(Deflater.NO_COMPRESSION);
            for (String internal : seen) {
                String entryName = internal + ".class";
                try (InputStream in = ClassLoader.getSystemResourceAsStream(entryName)) {
                    if (in == null) throw new RuntimeException("missing boot resource: " + entryName);
                    ByteArrayOutputStream buf = new ByteArrayOutputStream();
                    byte[] tmp = new byte[8192];
                    int n;
                    while ((n = in.read(tmp)) > 0) buf.write(tmp, 0, n);
                    byte[] bytes = buf.toByteArray();
                    ZipEntry ze = new ZipEntry(entryName);
                    z.putNextEntry(ze);
                    z.write(bytes);
                    z.closeEntry();
                }
            }
        }
    }
}
"#;
    let src_file = tool_dir.join("BootExtract.java");
    fs::write(&src_file, extractor_src).unwrap();
    let cc = Command::new("javac")
        .arg("-d")
        .arg(&tool_dir)
        .arg(&src_file)
        .output()
        .expect("javac BootExtract");
    assert!(
        cc.status.success(),
        "javac BootExtract failed:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out_jar = tool_dir.join("boot.jar");
    let mut cmd = Command::new("java");
    cmd.args(["-cp"])
        .arg(&tool_dir)
        .arg("BootExtract")
        .arg(&out_jar);
    for seed in seed_classes {
        cmd.arg(seed);
    }
    let run = cmd.output().expect("java BootExtract");
    assert!(
        run.status.success(),
        "java BootExtract failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    fs::read(&out_jar).unwrap()
}

#[test]
fn generic_super_this_calls_plain_jar_rollback_throws_type_var_and_metamorphic_variants_roundtrip()
{
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-t5-super-calls-{}-{nonce}",
        std::process::id()
    )));
    let src_dir = scratch.0.join("src/demo");
    let cls_dir = scratch.0.join("classes");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();

    let sources: &[(&str, &str)] = &[
        (
            "Range.java",
            r#"package demo;
import java.util.Comparator;
public class Range<T> {
    private final T min;
    private final T max;
    private final Comparator<T> cmp;
    Range(T element1, T element2, Comparator<T> comparator) {
        this.min = element1;
        this.max = element2;
        this.cmp = comparator;
    }
    public String describe() {
        return min + ":" + max + ":" + (cmp == null ? "null" : "cmp");
    }
}
"#,
        ),
        (
            "NumberRange.java",
            r#"package demo;
import java.util.Comparator;
public class NumberRange<N extends Number> extends Range<N> {
    public NumberRange(N number1, N number2, Comparator<N> comp) {
        super(number1, number2, comp);
    }
}
"#,
        ),
        (
            "DoubleRange.java",
            r#"package demo;
public final class DoubleRange extends NumberRange<Double> {
    public static DoubleRange of(Double a, Double b) {
        return new DoubleRange(a, b);
    }
    private DoubleRange(Double number1, Double number2) {
        super(number1, number2, null);
    }
}
"#,
        ),
        (
            "ThisDelegatorRange.java",
            r#"package demo;
public final class ThisDelegatorRange extends NumberRange<Double> {
    public ThisDelegatorRange(Double single) {
        this(single, single);
    }
    private ThisDelegatorRange(Double number1, Double number2) {
        super(number1, number2, null);
    }
}
"#,
        ),
        (
            "RawRange.java",
            r#"package demo;
@SuppressWarnings("rawtypes")
public final class RawRange extends NumberRange {
    public RawRange(Double a, Double b) {
        super(a, b, null);
    }
}
"#,
        ),
        // Metamorphic variant: renamed type params (`ValType`, `Elem`), swapped parameter order
        // `(Comparator<ValType>, ValType, ValType)`, and shifted offsets (extra local statement).
        (
            "SwappedParent.java",
            r#"package demo;
import java.util.Comparator;
public class SwappedParent<ValType extends Number> {
    private final ValType first;
    private final ValType second;
    protected SwappedParent(Comparator<ValType> ord, ValType first, ValType second) {
        this.first = first;
        this.second = second;
    }
    public String tag() {
        return first + "/" + second;
    }
}
"#,
        ),
        (
            "SwappedChild.java",
            r##"package demo;
public final class SwappedChild extends SwappedParent<Double> {
    private final int extra;
    public SwappedChild(Double left, Double right) {
        super(null, left, right);
        int shifted = 11;
        this.extra = shifted + 1;
    }
    public String summary() {
        return tag() + "#" + extra;
    }
}
"##,
        ),
        // Counterexample: varargs superclass constructor MUST refuse parameterized super and roll back!
        (
            "VarParent.java",
            r#"package demo;
public class VarParent<T extends Number> {
    public VarParent(T a) {}
    @SafeVarargs
    public VarParent(T... items) {}
}
"#,
        ),
        (
            "VarChild.java",
            r#"package demo;
public final class VarChild extends VarParent<Double> {
    public VarChild(Double a) {
        super(a);
    }
}
"#,
        ),
        // Overloaded null disambiguation compiled against single-ctor parent first, then recovered
        // against 2-ctor parent so bytecode carries bare `aconst_null`.
        (
            "OverParent.java",
            r#"package demo;
import java.util.Comparator;
public class OverParent<T extends Number> {
    private final String kind;
    protected OverParent(T x, Comparator<T> c) {
        this.kind = "comp:" + x + ":" + (c == null);
    }
    public String kind() {
        return kind;
    }
}
"#,
        ),
        (
            "OverChild.java",
            r#"package demo;
public final class OverChild extends OverParent<Double> {
    public OverChild(Double x) {
        super(x, null);
    }
}
"#,
        ),
        // T2 end-to-end: throws TypeVariable + omitted-caret concrete throws.
        (
            "ThrowsApi.java",
            r#"package demo;
import java.io.IOException;
import java.util.Arrays;
public final class ThrowsApi {
    private ThrowsApi() {}
    public static <T, E extends Throwable> T run(T[] arr, T x) throws E {
        Arrays.fill(arr, x);
        return arr[0];
    }
    public static <E extends IOException> String checkIo(String s) throws E {
        return s;
    }
    public static <T> T[] fillThrowing(T[] arr, T val) throws IOException {
        Arrays.fill(arr, val);
        return arr;
    }
}
"#,
        ),
        (
            "Driver.java",
            r#"package demo;
public class Driver {
    public static void main(String[] args) throws Exception {
        DoubleRange dr = DoubleRange.of(1.5, 2.5);
        ThisDelegatorRange td = new ThisDelegatorRange(3.5);
        RawRange rr = new RawRange(4.5, 5.5);
        SwappedChild sc = new SwappedChild(6.5, 7.5);
        OverChild oc = new OverChild(8.5);
        String r1 = ThrowsApi.<String, RuntimeException>run(new String[1], "ok");
        String r2 = ThrowsApi.<java.io.IOException>checkIo("io");
        String[] r3 = ThrowsApi.fillThrowing(new String[2], "z");
        System.out.println(dr.describe()
            + "|" + td.describe()
            + "|" + rr.describe()
            + "|" + sc.summary()
            + "|" + oc.kind()
            + "|" + r1 + "," + r2 + "," + r3[0] + r3[1]);
    }
}
"#,
        ),
    ];

    let mut paths = Vec::new();
    for (name, content) in sources {
        let path = src_dir.join(name);
        fs::write(&path, content).unwrap();
        paths.push(path);
    }
    let cc = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&cls_dir)
        .args(&paths)
        .output()
        .expect("javac orig");
    assert!(
        cc.status.success(),
        "javac orig failed:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let orig_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&cls_dir)
        .arg("demo.Driver")
        .output()
        .expect("java orig");
    assert!(
        orig_run.status.success(),
        "java orig failed:\n{}",
        String::from_utf8_lossy(&orig_run.stderr)
    );
    let orig_stdout = String::from_utf8(orig_run.stdout).unwrap();

    // Compile 2-constructor OverParent for overloaded null disambiguation test.
    let over_dir = scratch.0.join("over2");
    fs::create_dir_all(over_dir.join("src/demo")).unwrap();
    fs::create_dir_all(over_dir.join("cls")).unwrap();
    let over2_src = r#"package demo;
import java.util.Comparator;
public class OverParent<T extends Number> {
    private final String kind;
    protected OverParent(T x, Comparator<T> c) {
        this.kind = "comp:" + x + ":" + (c == null);
    }
    protected OverParent(T x, String s) {
        this.kind = "str:" + x + ":" + s;
    }
    public String kind() {
        return kind;
    }
}
"#;
    fs::write(over_dir.join("src/demo/OverParent.java"), over2_src).unwrap();
    let cc_over = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(over_dir.join("cls"))
        .arg(over_dir.join("src/demo/OverParent.java"))
        .output()
        .expect("javac over2");
    assert!(cc_over.status.success());

    let app_class_names = [
        "demo/Range",
        "demo/NumberRange",
        "demo/DoubleRange",
        "demo/ThisDelegatorRange",
        "demo/RawRange",
        "demo/SwappedParent",
        "demo/SwappedChild",
        "demo/VarParent",
        "demo/VarChild",
        "demo/OverParent",
        "demo/OverChild",
        "demo/ThrowsApi",
    ];
    let app_entries_owned: Vec<(Vec<u8>, Vec<u8>)> = app_class_names
        .iter()
        .map(|name| {
            let bytes = if *name == "demo/OverParent" {
                fs::read(over_dir.join("cls/demo/OverParent.class")).unwrap()
            } else {
                fs::read(cls_dir.join(format!("{name}.class"))).unwrap()
            };
            (format!("{name}.class").into_bytes(), bytes)
        })
        .collect();
    let app_entries: Vec<(&[u8], &[u8])> = app_entries_owned
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_slice()))
        .collect();
    let app_jar = jar(&app_entries);

    let boot_jar = host_boot_jdk_jar(
        &scratch.0,
        &[
            "java/lang/Object",
            "java/lang/Number",
            "java/lang/Double",
            "java/lang/String",
            "java/util/Comparator",
            "java/lang/Throwable",
            "java/lang/Exception",
            "java/io/IOException",
        ],
    );

    let engine = Engine::new();
    let mut b = task_budget(&[]).unwrap();
    let app_snap = engine.open(ArtifactInput::bytes(app_jar), &mut b).unwrap();
    let boot_snap = engine.open(ArtifactInput::bytes(boot_jar), &mut b).unwrap();

    let recover_explicit = |class_name: &str| -> String {
        let req = class_request(&app_snap, &boot_snap, class_name);
        let OperationOutcome::Performed(report) = engine
            .class_source(
                &[app_snap.clone(), boot_snap.clone()],
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("expected performed for {class_name}");
        };
        assert!(
            matches!(
                report.execution,
                ExecutionReport::Complete { .. }
                    | ExecutionReport::Partial {
                        reason: TerminationReason::Unsupported { .. },
                        ..
                    }
            ),
            "{class_name}: {:?}",
            report.execution
        );
        assert!(
            !report.text.contains("@bytecode"),
            "{class_name}:\n{}",
            report.text
        );
        report.text
    };

    let recover_plain = |class_name: &str| -> String {
        let req = ClassSourceRequest {
            source_target: SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal(class_name),
            },
            environment: EnvironmentRequest {
                snapshot: app_snap.id().clone(),
                scope: PhysicalScope::SnapshotAll,
                policy: EnvironmentPolicy::PlainJar,
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                loader: LoaderId("app".to_owned()),
            },
        };
        let OperationOutcome::Performed(report) = engine
            .class_source(
                std::slice::from_ref(&app_snap),
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("expected performed plain-jar for {class_name}");
        };
        assert!(
            matches!(
                report.execution,
                ExecutionReport::Complete { .. }
                    | ExecutionReport::Partial {
                        reason: TerminationReason::Unsupported { .. },
                        ..
                    }
            ),
            "{class_name} plain-jar: {:?}",
            report.execution
        );
        assert!(
            !report.text.contains("@bytecode"),
            "{class_name} plain-jar:\n{}",
            report.text
        );
        report.text
    };

    // 1. ExplicitDomains (boot JDK mounted): full generic recovery!
    let double_range_explicit = recover_explicit("demo/DoubleRange");
    assert!(
        double_range_explicit.contains("extends demo.NumberRange<java.lang.Double>"),
        "DoubleRange ExplicitDomains must keep parameterized superclass:\n{double_range_explicit}"
    );
    assert!(
        double_range_explicit.contains("super(number1, number2, null);"),
        "DoubleRange ExplicitDomains must lower super(number1, number2, null) without (Number) cast:\n{double_range_explicit}"
    );
    assert!(
        !double_range_explicit.contains("(java.lang.Number)"),
        "DoubleRange ExplicitDomains must not emit erased (Number) cast:\n{double_range_explicit}"
    );

    let this_delegator_explicit = recover_explicit("demo/ThisDelegatorRange");
    assert!(
        this_delegator_explicit.contains("extends demo.NumberRange<java.lang.Double>"),
        "ThisDelegatorRange must keep parameterized superclass:\n{this_delegator_explicit}"
    );
    assert!(
        this_delegator_explicit.contains("this(single, single);")
            && this_delegator_explicit.contains("super(number1, number2, null);"),
        "ThisDelegatorRange must lower both this(...) and super(...):\n{this_delegator_explicit}"
    );

    let raw_range_explicit = recover_explicit("demo/RawRange");
    assert!(
        raw_range_explicit.contains("class RawRange extends demo.NumberRange {"),
        "RawRange must remain raw:\n{raw_range_explicit}"
    );

    let swapped_child_explicit = recover_explicit("demo/SwappedChild");
    assert!(
        swapped_child_explicit.contains("extends demo.SwappedParent<java.lang.Double>")
            && swapped_child_explicit.contains("super(null, left, right);"),
        "Metamorphic SwappedChild must recover swapped super args:\n{swapped_child_explicit}"
    );

    let over_child_explicit = recover_explicit("demo/OverChild");
    assert!(
        over_child_explicit.contains("extends demo.OverParent<java.lang.Double>")
            && over_child_explicit
                .contains("super(x, (java.util.Comparator<java.lang.Double>) null);"),
        "OverChild must emit disambiguating Comparator<Double> cast on null:\n{over_child_explicit}"
    );

    let throws_api_explicit = recover_explicit("demo/ThrowsApi");
    assert!(
        throws_api_explicit.contains(
            "public static <T extends java.lang.Object, E extends java.lang.Throwable> T run(T[] arr, T x) throws E"
        ),
        "ThrowsApi.run must recover throws E:\n{throws_api_explicit}"
    );
    assert!(
        throws_api_explicit.contains(
            "public static <E extends java.io.IOException> java.lang.String checkIo(java.lang.String s) throws E"
        ),
        "ThrowsApi.checkIo must recover throws E extends IOException:\n{throws_api_explicit}"
    );
    assert!(
        throws_api_explicit.contains(
            "public static <T extends java.lang.Object> T[] fillThrowing(T[] arr, T val) throws java.io.IOException"
        ),
        "ThrowsApi.fillThrowing must preserve omitted-caret throws IOException:\n{throws_api_explicit}"
    );

    // Counterexample: VarChild (varargs parent constructor) must refuse parameterized super and roll back!
    let var_child_explicit = recover_explicit("demo/VarChild");
    assert!(
        var_child_explicit.contains("class VarChild extends demo.VarParent {"),
        "VarChild with varargs parent constructor must roll back to raw parent:\n{var_child_explicit}"
    );

    // 2. PlainJar (no JDK): DoubleRange NOW proves direct-superclass `super(number1, number2, null)`
    //    and preserves `extends demo.NumberRange<java.lang.Double>`, while VarChild/OverChild roll back cleanly!
    let double_range_plain = recover_plain("demo/DoubleRange");
    assert!(
        double_range_plain.contains("extends demo.NumberRange<java.lang.Double>")
            && double_range_plain.contains("super(number1, number2, null);")
            && !double_range_plain.contains("(java.lang.Number)"),
        "DoubleRange under plain-jar must preserve parameterized NumberRange<Double> and super(number1, number2, null):\n{double_range_plain}"
    );
    let var_child_plain = recover_plain("demo/VarChild");
    assert!(
        var_child_plain.contains("class VarChild extends demo.VarParent {")
            && !var_child_plain.contains("extends demo.VarParent<"),
        "VarChild under plain-jar must roll back to raw VarParent:\n{var_child_plain}"
    );
    let over_child_plain = recover_plain("demo/OverChild");
    assert!(
        over_child_plain.contains("class OverChild extends demo.OverParent {")
            && !over_child_plain.contains("extends demo.OverParent<"),
        "OverChild under plain-jar (2 arity-2 ctors) must roll back to raw OverParent:\n{over_child_plain}"
    );

    // 3. Recompile ALL recovered ExplicitDomains classes + Driver against original parent classes
    //    (with 2-ctor OverParent!) and execute under `java -Xverify:all`, verifying exact stdout match!
    let recomp_src = scratch.0.join("recomp_explicit/src/demo");
    let recomp_cls = scratch.0.join("recomp_explicit/cls");
    fs::create_dir_all(&recomp_src).unwrap();
    fs::create_dir_all(&recomp_cls).unwrap();
    // Copy original non-recovered parent classes into recomp_cls (with 2-ctor OverParent!).
    for parent in ["Range", "NumberRange", "SwappedParent", "VarParent"] {
        fs::create_dir_all(recomp_cls.join("demo")).unwrap();
        fs::copy(
            cls_dir.join(format!("demo/{parent}.class")),
            recomp_cls.join(format!("demo/{parent}.class")),
        )
        .unwrap();
    }
    fs::copy(
        over_dir.join("cls/demo/OverParent.class"),
        recomp_cls.join("demo/OverParent.class"),
    )
    .unwrap();
    for (file, text) in [
        ("DoubleRange.java", &double_range_explicit),
        ("ThisDelegatorRange.java", &this_delegator_explicit),
        ("RawRange.java", &raw_range_explicit),
        ("SwappedChild.java", &swapped_child_explicit),
        ("OverChild.java", &over_child_explicit),
        ("VarChild.java", &var_child_explicit),
        ("ThrowsApi.java", &throws_api_explicit),
    ] {
        fs::write(recomp_src.join(file), text).unwrap();
    }
    fs::write(recomp_src.join("Driver.java"), sources.last().unwrap().1).unwrap();
    let cc2 = Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&recomp_cls)
        .args(["-d"])
        .arg(&recomp_cls)
        .arg(recomp_src.join("DoubleRange.java"))
        .arg(recomp_src.join("ThisDelegatorRange.java"))
        .arg(recomp_src.join("RawRange.java"))
        .arg(recomp_src.join("SwappedChild.java"))
        .arg(recomp_src.join("OverChild.java"))
        .arg(recomp_src.join("VarChild.java"))
        .arg(recomp_src.join("ThrowsApi.java"))
        .arg(recomp_src.join("Driver.java"))
        .output()
        .expect("javac recomp explicit");
    assert!(
        cc2.status.success(),
        "ExplicitDomains recovered sources failed to compile:\n{}",
        String::from_utf8_lossy(&cc2.stderr)
    );
    let recomp_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&recomp_cls)
        .arg("demo.Driver")
        .output()
        .expect("java recomp explicit");
    assert!(
        recomp_run.status.success(),
        "java recomp explicit failed:\n{}",
        String::from_utf8_lossy(&recomp_run.stderr)
    );
    assert_eq!(String::from_utf8(recomp_run.stdout).unwrap(), orig_stdout);

    // 4. Verify plain-jar DoubleRange compiles cleanly against original NumberRange.class and preserves getGenericSuperclass()!
    let plain_src = scratch.0.join("recomp_plain/src/demo");
    let plain_cls = scratch.0.join("recomp_plain/cls");
    fs::create_dir_all(&plain_src).unwrap();
    fs::create_dir_all(plain_cls.join("demo")).unwrap();
    for parent in ["Range", "NumberRange"] {
        fs::copy(
            cls_dir.join(format!("demo/{parent}.class")),
            plain_cls.join(format!("demo/{parent}.class")),
        )
        .unwrap();
    }
    fs::write(plain_src.join("DoubleRange.java"), &double_range_plain).unwrap();
    fs::write(
        plain_src.join("PlainDriver.java"),
        "package demo;\npublic class PlainDriver {\n    public static void main(String[] args) {\n        System.out.println(DoubleRange.of(1.5, 2.5).describe() + \"|\" + DoubleRange.class.getGenericSuperclass());\n    }\n}\n",
    )
    .unwrap();
    let cc_plain = Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&plain_cls)
        .args(["-d"])
        .arg(&plain_cls)
        .arg(plain_src.join("DoubleRange.java"))
        .arg(plain_src.join("PlainDriver.java"))
        .output()
        .expect("javac recomp plain");
    assert!(
        cc_plain.status.success(),
        "plain-jar DoubleRange failed to compile:\n{}\n--- source ---\n{double_range_plain}",
        String::from_utf8_lossy(&cc_plain.stderr)
    );
    let plain_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&plain_cls)
        .arg("demo.PlainDriver")
        .output()
        .expect("java recomp plain");
    assert!(plain_run.status.success());
    assert_eq!(
        String::from_utf8(plain_run.stdout).unwrap().trim(),
        "1.5:2.5:null|demo.NumberRange<java.lang.Double>"
    );
}

#[test]
fn plain_jar_primitive_and_bare_super_calls_preserve_generic_parent_while_array_and_ref_roll_back()
{
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-b1-plain-jar-super-{}-{nonce}",
        std::process::id()
    )));
    let src_dir = scratch.0.join("src/pjar");
    let cls_dir = scratch.0.join("orig");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();

    let sources: &[(&str, &str)] = &[
        (
            "IntBase.java",
            r#"package pjar;
public class IntBase<T> {
    private final int cap;
    public IntBase(int cap) {
        this.cap = cap;
    }
    public int cap() {
        return cap;
    }
}
"#,
        ),
        (
            "IntSub.java",
            r#"package pjar;
public final class IntSub extends IntBase<String> {
    public IntSub(int cap) {
        super(cap);
    }
}
"#,
        ),
        (
            "BareBase.java",
            r#"package pjar;
public class BareBase<T> {
    public BareBase() {}
    public int tag() {
        return 7;
    }
}
"#,
        ),
        (
            "BareSub.java",
            r#"package pjar;
public final class BareSub extends BareBase<String> {
    public BareSub() {
        super();
    }
}
"#,
        ),
        (
            "ArrBase.java",
            r#"package pjar;
public class ArrBase<T> {
    private final int len;
    public ArrBase(int[] xs) {
        this.len = xs.length;
    }
    public int len() {
        return len;
    }
}
"#,
        ),
        (
            "ArrSub.java",
            r#"package pjar;
public final class ArrSub extends ArrBase<String> {
    public ArrSub(int[] xs) {
        super(xs);
    }
}
"#,
        ),
        (
            "RefBase.java",
            r#"package pjar;
import java.util.Comparator;
public class RefBase<N extends Number> {
    private final N first;
    private final N second;
    public RefBase(N a, N b, Comparator<N> c) {
        this.first = a;
        this.second = b;
    }
    public String pair() {
        return first + ":" + second;
    }
}
"#,
        ),
        (
            "RefSub.java",
            r#"package pjar;
public final class RefSub extends RefBase<Double> {
    public RefSub(Double a, Double b) {
        super(a, b, null);
    }
}
"#,
        ),
        (
            "Driver.java",
            r#"package pjar;
public class Driver {
    public static void main(String[] args) {
        IntSub is = new IntSub(16);
        BareSub bs = new BareSub();
        ArrSub as = new ArrSub(new int[] {1, 2, 3});
        RefSub rs = new RefSub(1.5, 2.5);
        System.out.println(is.cap()
            + "|" + IntSub.class.getGenericSuperclass()
            + "|" + bs.tag()
            + "|" + BareSub.class.getGenericSuperclass()
            + "|" + as.len()
            + "|" + rs.pair()
            + "|" + RefSub.class.getGenericSuperclass());
    }
}
"#,
        ),
    ];

    let mut paths = Vec::new();
    for (name, content) in sources {
        let path = src_dir.join(name);
        fs::write(&path, content).unwrap();
        paths.push(path);
    }
    let cc = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&cls_dir)
        .args(&paths)
        .output()
        .expect("javac orig");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let orig_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&cls_dir)
        .arg("pjar.Driver")
        .output()
        .expect("java orig");
    assert!(orig_run.status.success());
    let orig_stdout = String::from_utf8(orig_run.stdout).unwrap();

    let class_names = [
        "pjar/IntBase",
        "pjar/IntSub",
        "pjar/BareBase",
        "pjar/BareSub",
        "pjar/ArrBase",
        "pjar/ArrSub",
        "pjar/RefBase",
        "pjar/RefSub",
    ];
    let entries_owned: Vec<(Vec<u8>, Vec<u8>)> = class_names
        .iter()
        .map(|name| {
            (
                format!("{name}.class").into_bytes(),
                fs::read(cls_dir.join(format!("{name}.class"))).unwrap(),
            )
        })
        .collect();
    let entries: Vec<(&[u8], &[u8])> = entries_owned
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_slice()))
        .collect();
    let app_jar = jar(&entries);

    let engine = Engine::new();
    let mut b = task_budget(&[]).unwrap();
    let app_snap = engine.open(ArtifactInput::bytes(app_jar), &mut b).unwrap();

    let recover_plain = |class_name: &str| -> String {
        let req = ClassSourceRequest {
            source_target: SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal(class_name),
            },
            environment: EnvironmentRequest {
                snapshot: app_snap.id().clone(),
                scope: PhysicalScope::SnapshotAll,
                policy: EnvironmentPolicy::PlainJar,
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                loader: LoaderId("app".to_owned()),
            },
        };
        let OperationOutcome::Performed(report) = engine
            .class_source(
                std::slice::from_ref(&app_snap),
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("expected performed plain-jar for {class_name}");
        };
        assert!(
            !report.text.contains("@bytecode"),
            "{class_name}:\n{}",
            report.text
        );
        report.text
    };

    let int_sub = recover_plain("pjar/IntSub");
    assert!(
        int_sub.contains("extends pjar.IntBase<java.lang.String>"),
        "IntSub super(int) must preserve parameterized parent under plain-jar:\n{int_sub}"
    );
    let bare_sub = recover_plain("pjar/BareSub");
    assert!(
        bare_sub.contains("extends pjar.BareBase<java.lang.String>"),
        "BareSub super() must preserve parameterized parent under plain-jar:\n{bare_sub}"
    );
    let arr_sub = recover_plain("pjar/ArrSub");
    assert!(
        arr_sub.contains("class ArrSub extends pjar.ArrBase {")
            && !arr_sub.contains("extends pjar.ArrBase<"),
        "ArrSub super(int[]) must conservatively roll back to raw parent under plain-jar:\n{arr_sub}"
    );
    let ref_sub = recover_plain("pjar/RefSub");
    assert!(
        ref_sub.contains("extends pjar.RefBase<java.lang.Double>")
            && ref_sub.contains("super(a, b, null);")
            && !ref_sub.contains("(java.lang.Number)"),
        "RefSub super(Double, Double, null) must preserve parameterized RefBase<Double> under plain-jar:\n{ref_sub}"
    );

    // Recompile ALL 4 recovered plain-jar subclasses + Driver against original parent `.class`
    // files and verify exact stdout parity (including `getGenericSuperclass()` for IntSub/BareSub!).
    let recomp_src = scratch.0.join("recomp/src/pjar");
    let recomp_cls = scratch.0.join("recomp/cls");
    fs::create_dir_all(&recomp_src).unwrap();
    fs::create_dir_all(recomp_cls.join("pjar")).unwrap();
    for base in ["IntBase", "BareBase", "ArrBase", "RefBase"] {
        fs::copy(
            cls_dir.join(format!("pjar/{base}.class")),
            recomp_cls.join(format!("pjar/{base}.class")),
        )
        .unwrap();
    }
    for (file, text) in [
        ("IntSub.java", &int_sub),
        ("BareSub.java", &bare_sub),
        ("ArrSub.java", &arr_sub),
        ("RefSub.java", &ref_sub),
    ] {
        fs::write(recomp_src.join(file), text).unwrap();
    }
    fs::write(recomp_src.join("Driver.java"), sources.last().unwrap().1).unwrap();
    let cc2 = Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&recomp_cls)
        .args(["-d"])
        .arg(&recomp_cls)
        .arg(recomp_src.join("IntSub.java"))
        .arg(recomp_src.join("BareSub.java"))
        .arg(recomp_src.join("ArrSub.java"))
        .arg(recomp_src.join("RefSub.java"))
        .arg(recomp_src.join("Driver.java"))
        .output()
        .expect("javac recomp plain-jar");
    assert!(
        cc2.status.success(),
        "plain-jar recovered subclasses failed to compile:\n{}",
        String::from_utf8_lossy(&cc2.stderr)
    );
    let recomp_run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&recomp_cls)
        .arg("pjar.Driver")
        .output()
        .expect("java recomp plain-jar");
    assert!(
        recomp_run.status.success(),
        "{}",
        String::from_utf8_lossy(&recomp_run.stderr)
    );
    assert_eq!(String::from_utf8(recomp_run.stdout).unwrap(), orig_stdout);
}

#[test]
#[ignore = "requires local commons-lang3-3.14.0.jar"]
fn commons_lang3_real_jar_smoke_explicit_domains_and_plain_jar_roundtrip() {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let jar_path = std::env::var_os("COMMONS_LANG3_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").expect("HOME")).join(
                ".m2/repository/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar",
            )
        });
    assert!(
        jar_path.is_file(),
        "commons-lang3-3.14.0.jar not found at {}",
        jar_path.display()
    );
    let commons_bytes = fs::read(&jar_path).expect("read commons-lang3 jar");

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-commons-lang3-smoke-{}-{nonce}",
        std::process::id()
    )));
    fs::create_dir_all(&scratch.0).unwrap();

    let boot_jar = host_boot_jdk_jar(
        &scratch.0,
        &[
            "java/io/Serializable",
            "java/lang/Class",
            "java/lang/Comparable",
            "java/lang/Deprecated",
            "java/lang/Double",
            "java/lang/IllegalArgumentException",
            "java/lang/Integer",
            "java/lang/Long",
            "java/lang/Number",
            "java/lang/Object",
            "java/lang/String",
            "java/lang/StringBuilder",
            "java/util/Arrays",
            "java/util/Comparator",
            "java/util/Objects",
        ],
    );

    let engine = Engine::new();
    let mut b = task_budget(&[]).unwrap();
    let app_snap = engine
        .open(ArtifactInput::bytes(commons_bytes), &mut b)
        .unwrap();
    let boot_snap = engine.open(ArtifactInput::bytes(boot_jar), &mut b).unwrap();

    let recover_explicit = |class_name: &str| -> String {
        let req = class_request(&app_snap, &boot_snap, class_name);
        let OperationOutcome::Performed(report) = engine
            .class_source(
                &[app_snap.clone(), boot_snap.clone()],
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("expected performed for {class_name}");
        };
        assert!(
            !report.text.contains("@bytecode"),
            "{class_name}:\n{}",
            report.text
        );
        report.text
    };

    let recover_plain = |class_name: &str| -> String {
        let req = ClassSourceRequest {
            source_target: SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal(class_name),
            },
            environment: EnvironmentRequest {
                snapshot: app_snap.id().clone(),
                scope: PhysicalScope::SnapshotAll,
                policy: EnvironmentPolicy::PlainJar,
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                loader: LoaderId("app".to_owned()),
            },
        };
        let OperationOutcome::Performed(report) = engine
            .class_source(
                std::slice::from_ref(&app_snap),
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .unwrap()
        else {
            panic!("expected performed plain-jar for {class_name}");
        };
        assert!(
            !report.text.contains("@bytecode"),
            "{class_name} plain-jar:\n{}",
            report.text
        );
        report.text
    };

    // 1. ExplicitDomains (real host boot JDK): full generic recovery on all 4 real commons-lang3 classes!
    let double_range = recover_explicit("org/apache/commons/lang3/DoubleRange");
    let integer_range = recover_explicit("org/apache/commons/lang3/IntegerRange");
    let long_range = recover_explicit("org/apache/commons/lang3/LongRange");
    let array_fill = recover_explicit("org/apache/commons/lang3/ArrayFill");

    assert!(
        double_range.contains("extends org.apache.commons.lang3.NumberRange<java.lang.Double>")
            && double_range.contains("super(number1, number2, null);")
            && !double_range.contains("(java.lang.Number)"),
        "DoubleRange ExplicitDomains:\n{double_range}"
    );
    assert!(
        integer_range.contains("extends org.apache.commons.lang3.NumberRange<java.lang.Integer>")
            && integer_range.contains("super(number1, number2, null);")
            && !integer_range.contains("(java.lang.Number)"),
        "IntegerRange ExplicitDomains:\n{integer_range}"
    );
    assert!(
        long_range.contains("extends org.apache.commons.lang3.NumberRange<java.lang.Long>")
            && long_range.contains("super(number1, number2, null);")
            && !long_range.contains("(java.lang.Number)"),
        "LongRange ExplicitDomains:\n{long_range}"
    );
    assert!(
        array_fill.contains("public static <T extends java.lang.Object> T[] fill(T[] a, T val)"),
        "ArrayFill ExplicitDomains:\n{array_fill}"
    );

    // Recompile all 4 ExplicitDomains outputs + downstream UseFill caller against real commons-lang3 jar!
    let use_fill_src = r#"package smoke;
import org.apache.commons.lang3.ArrayFill;
import org.apache.commons.lang3.DoubleRange;
import org.apache.commons.lang3.IntegerRange;
import org.apache.commons.lang3.LongRange;
public class UseFill {
    public static void main(String[] args) {
        String[] s = ArrayFill.fill(new String[2], "a");
        int[] iv = ArrayFill.fill(new int[2], 7);
        DoubleRange dr = DoubleRange.of(1.5, 2.5);
        IntegerRange ir = IntegerRange.of(3, 9);
        LongRange lr = LongRange.of(10L, 20L);
        System.out.println(s[0] + s[1]
            + "|" + iv[0] + iv[1]
            + "|" + dr.getMinimum() + ":" + dr.getMaximum()
            + "|" + ir.getMinimum() + ":" + ir.getMaximum()
            + "|" + lr.getMinimum() + ":" + lr.getMaximum());
    }
}
"#;
    let orig_cls = scratch.0.join("orig_smoke");
    let orig_src = scratch.0.join("orig_src/smoke");
    fs::create_dir_all(&orig_cls).unwrap();
    fs::create_dir_all(&orig_src).unwrap();
    fs::write(orig_src.join("UseFill.java"), use_fill_src).unwrap();
    let cc_orig = Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&jar_path)
        .args(["-d"])
        .arg(&orig_cls)
        .arg(orig_src.join("UseFill.java"))
        .output()
        .expect("javac orig UseFill");
    assert!(
        cc_orig.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_orig.stderr)
    );
    let orig_cp = format!("{}:{}", orig_cls.display(), jar_path.display());
    let run_orig = Command::new("java")
        .args(["-Xverify:all", "-cp", &orig_cp, "smoke.UseFill"])
        .output()
        .expect("java orig UseFill");
    assert!(
        run_orig.status.success(),
        "{}",
        String::from_utf8_lossy(&run_orig.stderr)
    );
    let orig_stdout = String::from_utf8(run_orig.stdout).unwrap();

    let exp_src = scratch.0.join("explicit_src");
    let exp_pkg = exp_src.join("org/apache/commons/lang3");
    let exp_smoke = exp_src.join("smoke");
    let exp_cls = scratch.0.join("explicit_cls");
    fs::create_dir_all(&exp_pkg).unwrap();
    fs::create_dir_all(&exp_smoke).unwrap();
    fs::create_dir_all(&exp_cls).unwrap();
    fs::write(exp_pkg.join("DoubleRange.java"), &double_range).unwrap();
    fs::write(exp_pkg.join("IntegerRange.java"), &integer_range).unwrap();
    fs::write(exp_pkg.join("LongRange.java"), &long_range).unwrap();
    fs::write(exp_pkg.join("ArrayFill.java"), &array_fill).unwrap();
    fs::write(exp_smoke.join("UseFill.java"), use_fill_src).unwrap();
    let cc_exp = Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&jar_path)
        .args(["-d"])
        .arg(&exp_cls)
        .arg(exp_pkg.join("DoubleRange.java"))
        .arg(exp_pkg.join("IntegerRange.java"))
        .arg(exp_pkg.join("LongRange.java"))
        .arg(exp_pkg.join("ArrayFill.java"))
        .arg(exp_smoke.join("UseFill.java"))
        .output()
        .expect("javac explicit commons-lang3");
    assert!(
        cc_exp.status.success(),
        "ExplicitDomains commons-lang3 recompile failed:\n{}",
        String::from_utf8_lossy(&cc_exp.stderr)
    );
    let exp_cp = format!("{}:{}", exp_cls.display(), jar_path.display());
    let run_exp = Command::new("java")
        .args(["-Xverify:all", "-cp", &exp_cp, "smoke.UseFill"])
        .output()
        .expect("java explicit commons-lang3");
    assert!(
        run_exp.status.success(),
        "{}",
        String::from_utf8_lossy(&run_exp.stderr)
    );
    assert_eq!(String::from_utf8(run_exp.stdout).unwrap(), orig_stdout);

    // 2. PlainJar (no JDK): DoubleRange / IntegerRange / LongRange NOW prove direct-superclass
    //    `super(number1, number2, null)` and preserve `extends org.apache.commons.lang3.NumberRange<...>`!
    let double_plain = recover_plain("org/apache/commons/lang3/DoubleRange");
    let integer_plain = recover_plain("org/apache/commons/lang3/IntegerRange");
    let long_plain = recover_plain("org/apache/commons/lang3/LongRange");
    for (label, arg_type, text) in [
        ("DoubleRange", "java.lang.Double", &double_plain),
        ("IntegerRange", "java.lang.Integer", &integer_plain),
        ("LongRange", "java.lang.Long", &long_plain),
    ] {
        assert!(
            text.contains(&format!(
                "extends org.apache.commons.lang3.NumberRange<{arg_type}>"
            )) && text.contains("super(number1, number2, null);")
                && !text.contains("(java.lang.Number)"),
            "{label} plain-jar must preserve parameterized NumberRange<{arg_type}> and super(number1, number2, null):\n{text}"
        );
    }
    let plain_src = scratch.0.join("plain_src/org/apache/commons/lang3");
    let plain_smoke = scratch.0.join("plain_src/smoke");
    let plain_cls = scratch.0.join("plain_cls");
    fs::create_dir_all(&plain_src).unwrap();
    fs::create_dir_all(&plain_smoke).unwrap();
    fs::create_dir_all(&plain_cls).unwrap();
    fs::write(plain_src.join("DoubleRange.java"), &double_plain).unwrap();
    fs::write(plain_src.join("IntegerRange.java"), &integer_plain).unwrap();
    fs::write(plain_src.join("LongRange.java"), &long_plain).unwrap();
    fs::write(
        plain_smoke.join("PlainSmoke.java"),
        r#"package smoke;
import org.apache.commons.lang3.DoubleRange;
import org.apache.commons.lang3.IntegerRange;
import org.apache.commons.lang3.LongRange;
public class PlainSmoke {
    public static void main(String[] args) {
        DoubleRange dr = DoubleRange.of(1.5, 2.5);
        IntegerRange ir = IntegerRange.of(3, 9);
        LongRange lr = LongRange.of(10L, 20L);
        System.out.println(dr.getMinimum() + ":" + dr.getMaximum()
            + "|" + ir.getMinimum() + ":" + ir.getMaximum()
            + "|" + lr.getMinimum() + ":" + lr.getMaximum()
            + "|" + DoubleRange.class.getGenericSuperclass()
            + "|" + IntegerRange.class.getGenericSuperclass()
            + "|" + LongRange.class.getGenericSuperclass());
    }
}
"#,
    )
    .unwrap();
    let cc_plain = Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&jar_path)
        .args(["-d"])
        .arg(&plain_cls)
        .arg(plain_src.join("DoubleRange.java"))
        .arg(plain_src.join("IntegerRange.java"))
        .arg(plain_src.join("LongRange.java"))
        .arg(plain_smoke.join("PlainSmoke.java"))
        .output()
        .expect("javac plain commons-lang3");
    assert!(
        cc_plain.status.success(),
        "PlainJar commons-lang3 recompile failed:\n{}",
        String::from_utf8_lossy(&cc_plain.stderr)
    );
    let plain_cp = format!("{}:{}", plain_cls.display(), jar_path.display());
    let run_plain = Command::new("java")
        .args(["-Xverify:all", "-cp", &plain_cp, "smoke.PlainSmoke"])
        .output()
        .expect("java plain commons-lang3");
    assert!(
        run_plain.status.success(),
        "{}",
        String::from_utf8_lossy(&run_plain.stderr)
    );
    assert_eq!(
        String::from_utf8(run_plain.stdout).unwrap().trim(),
        "1.5:2.5|3:9|10:20|org.apache.commons.lang3.NumberRange<java.lang.Double>|org.apache.commons.lang3.NumberRange<java.lang.Integer>|org.apache.commons.lang3.NumberRange<java.lang.Long>"
    );
}
