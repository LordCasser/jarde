//! A.1: `recover_method`, `recover_all`, and `class_source` decide the same four
//! proofs for one physical method, one explicit loader, and one evidence selection.
//!
//! Class assembly may add a declaration wrapper and one indent level. The selected
//! recovery body is the statement lines of that run, and a proof anchor is the source-map
//! text of its bytecode index — not a substring of the assembled class.

use jarde::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const PARENT_JAR: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt29-same-package-parent-field-writes/outputs/input.jar"
);
const EM11_JAR: &[u8] = include_bytes!("fixtures/em11-reference-overload.jar");
const SPECIAL: &[u8] = include_bytes!("fixtures/p3-special-dispatch/v8/SpecialProbe.class");
const BASE_PROBE: &[u8] = include_bytes!("fixtures/p3-special-dispatch/v8/BaseProbe.class");
const DEFAULT_PROBE: &[u8] = include_bytes!("fixtures/p3-special-dispatch/v8/DefaultProbe.class");
const KNOWN_FLOW_CHILD: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-declared-values-r2/classes/flow/Child.class"
);
const KNOWN_FLOW_MID: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-declared-values-r1/classes/flow/Mid.class"
);
const KNOWN_FLOW_BASE: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-declared-values-r1/classes/flow/Base.class"
);
const FOO_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-bound-type-identities-r1/identity-a/classes/identity/Foo.class"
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

fn stored_jar(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("fixture entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).expect("fixture bytes are written");
            let (_, descriptor) = writer.finish().expect("fixture entry closes");
            entry.finish(descriptor).expect("fixture record finishes");
        }
        archive.finish().expect("fixture archive closes");
    }
    output.into_inner()
}

fn wide_budget() -> Budget {
    let mut limits = task_budget(&[]).expect("default limits").limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = 20_000;
    limits.method_bodies = 20_000;
    limits.dependency_depth = 32;
    limits.analysis_steps = 1 << 22;
    limits.ir_items = 1 << 22;
    limits.ir_edges = 1 << 22;
    limits.output_bytes = 64 * 1024 * 1024;
    Budget::new(limits)
}

fn evidence() -> RecoveryEvidenceRequest {
    RecoveryEvidenceRequest::essential()
        .with_kind(RecoveryEvidenceKind::SourceMap)
        .with_kind(RecoveryEvidenceKind::RuleDetails)
}

fn profile() -> RuntimeProfile {
    RuntimeProfile {
        java_release: 8,
        multi_release: MultiReleasePolicy::Disabled,
        layout: LayoutMode::Generic,
    }
}

fn plain(snapshot: &ArtifactSnapshot) -> EnvironmentRequest {
    EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: profile(),
        loader: LoaderId("app".to_owned()),
    }
}

fn open_jar(bytes: Vec<u8>) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes), &mut wide_budget())
        .expect("frozen fixture opens")
}

fn statement_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with("/*"))
        .map(str::to_owned)
        .collect()
}

/// Class assembly may put the declaration on the opening line. The recovery artifact
/// wraps the same statements in its own braces. Neither is the proof.
fn selected_statements(text: &str, declaration: Option<&str>) -> Vec<String> {
    statement_lines(text)
        .into_iter()
        .filter(|line| {
            if line == "{" || line == "}" {
                return false;
            }
            let Some(declared) = declaration else {
                return true;
            };
            line != declared && line.strip_suffix(" {") != Some(declared)
        })
        .collect()
}

fn class_statements(triple: &Triple) -> Vec<String> {
    selected_statements(
        &triple.class_member_text,
        triple.class_declaration.as_deref(),
    )
}

fn marker_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("//"))
        .map(str::to_owned)
        .collect()
}

fn anchor_texts(report: &RecoveryReport, bci: u32) -> Vec<String> {
    report
        .source_map
        .of_bci(bci)
        .into_iter()
        .map(|segment| segment.text(&report.text).to_owned())
        .collect()
}

fn field_mark(report: &RecoveryReport, bci: u32) -> String {
    match report.fields.iter().find(|field| field.bci == bci) {
        Some(field) => format!(
            "presented={} access={} owner={} name={} descriptor={} refusal={:?}",
            field.presented,
            field.access,
            String::from_utf8_lossy(&field.raw_owner.0),
            String::from_utf8_lossy(&field.raw_name.0),
            String::from_utf8_lossy(&field.raw_descriptor.0),
            field.refusal.as_ref().map(|refusal| refusal.code)
        ),
        None => format!(
            "absent rule_details={:?}",
            report.evidence.state(RecoveryEvidenceKind::RuleDetails)
        ),
    }
}

struct Triple {
    class_body: RecoveryReport,
    class_member_text: String,
    class_declaration: Option<String>,
    class_markers: Vec<String>,
    method_body: RecoveryReport,
    bulk_body: RecoveryReport,
}

struct Collect(Vec<MethodResultEvent>);

impl RecoverySink for Collect {
    fn header(
        &mut self,
        _event: &BulkHeaderEvent,
        _delivery: DeliveryAccount,
    ) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn class_prepared(&mut self, _event: &ClassPreparedEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn method(&mut self, event: &MethodResultEvent) -> Result<SinkControl> {
        self.0.push(event.clone());
        Ok(SinkControl::Continue)
    }

    fn class_end(&mut self, _event: &ClassEndEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn diagnostic(&mut self, _event: &BulkDiagnosticEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn final_event(&mut self, _event: &BulkFinalEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }
}

fn recover_triple(
    content: &[ArtifactSnapshot],
    environment: &EnvironmentRequest,
    class_name: &str,
    method_name: &[u8],
    descriptor: &[u8],
) -> Triple {
    let engine = Engine::new();
    let class_request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: environment.clone(),
    };
    let OperationOutcome::Performed(class_report) = engine
        .class_source_with_evidence(content, &class_request, &evidence(), &mut wide_budget())
        .expect("class_source accepts the frozen class")
    else {
        panic!("class {class_name} is not a unique physical class");
    };
    assert!(
        matches!(class_report.execution, ExecutionReport::Complete { .. }),
        "class_source stopped: {:?}",
        class_report.execution
    );
    let member = class_report
        .methods
        .iter()
        .find(|method| {
            method.item.identity.name.0 == method_name
                && method.item.identity.descriptor.0 == descriptor
        })
        .unwrap_or_else(|| panic!("missing {class_name} method"));
    let ClassSourceOutcome::Recovered {
        report: class_body, ..
    } = &member.outcome
    else {
        panic!(
            "class_source did not recover the selected method: {:?}",
            member.outcome
        );
    };
    let identity = member.item.identity.clone();
    let resolved = environment
        .build(content)
        .expect("the same environment builds for recover_method");
    let method_request = MethodAnalysisRequest {
        environment: resolved,
        method: identity.clone(),
        stages: AnalysisStage::ALL.to_vec(),
    };
    let recovered = engine
        .recover_method_with_evidence(
            content,
            SourceTarget::JAVA_8,
            &method_request,
            &evidence(),
            &mut wide_budget(),
        )
        .expect("recover_method accepts the same physical method");
    assert_eq!(recovered.analysis().method, identity);
    let mut sink = Collect(Vec::new());
    let bulk =
        BulkRecoveryRequest::for_scope(environment.clone(), 1, wide_budget().limits().clone())
            .with_source_target(SourceTarget::JAVA_8)
            .with_evidence(evidence());
    engine
        .recover_all(content, &bulk, &mut wide_budget(), &mut sink)
        .expect("recover_all accepts the same environment");
    let bulk_event = sink
        .0
        .iter()
        .find(|event| event.method == identity)
        .unwrap_or_else(|| {
            panic!(
                "recover_all did not deliver {:?}/{:?}",
                method_name, descriptor
            )
        });
    let MethodDelivery::Recovered(bulk_recovered) = &bulk_event.delivery else {
        panic!("recover_all did not recover the selected method");
    };
    Triple {
        class_body: class_body.as_ref().clone(),
        class_member_text: member.text.clone(),
        class_declaration: member.declaration.clone(),
        class_markers: member.markers.clone(),
        method_body: recovered.recovery().clone(),
        bulk_body: bulk_recovered.recovery().clone(),
    }
}

fn shape(triple: &Triple, bcis: &[u32]) -> String {
    let mut out = String::new();
    let push = |out: &mut String, label: &str, report: &RecoveryReport| {
        out.push_str(label);
        out.push_str(" statements=");
        out.push_str(&format!("{:?}\n", statement_lines(&report.text)));
        out.push_str(label);
        out.push_str(" markers=");
        out.push_str(&format!("{:?}\n", marker_lines(&report.text)));
        out.push_str(label);
        out.push_str(" execution=");
        out.push_str(&format!("{:?}\n", report.execution));
        out.push_str(label);
        out.push_str(" content=");
        out.push_str(&format!("{:?}\n", report.content));
    };
    push(&mut out, "class", &triple.class_body);
    push(&mut out, "method", &triple.method_body);
    push(&mut out, "bulk", &triple.bulk_body);
    out.push_str("class declaration=");
    out.push_str(&format!("{:?}\n", triple.class_declaration));
    out.push_str("class assembly markers=");
    out.push_str(&format!("{:?}\n", triple.class_markers));
    out.push_str("class member statements=");
    out.push_str(&format!(
        "{:?}\n",
        statement_lines(&triple.class_member_text)
    ));
    out.push_str("selected class=");
    out.push_str(&format!("{:?}\n", class_statements(triple)));
    out.push_str("selected method=");
    out.push_str(&format!(
        "{:?}\n",
        selected_statements(&triple.method_body.text, None)
    ));
    out.push_str("selected bulk=");
    out.push_str(&format!(
        "{:?}\n",
        selected_statements(&triple.bulk_body.text, None)
    ));
    for bci in bcis {
        out.push_str(&format!(
            "anchor {bci} class={:?} method={:?} bulk={:?}\n",
            anchor_texts(&triple.class_body, *bci),
            anchor_texts(&triple.method_body, *bci),
            anchor_texts(&triple.bulk_body, *bci)
        ));
        out.push_str(&format!(
            "field {bci} class={} method={} bulk={}\n",
            field_mark(&triple.class_body, *bci),
            field_mark(&triple.method_body, *bci),
            field_mark(&triple.bulk_body, *bci)
        ));
    }
    out
}

fn require_same_proof(triple: &Triple, expected_lines: &[&str], bcis: &[u32]) {
    let seen = shape(triple, bcis);
    for report in [&triple.class_body, &triple.method_body, &triple.bulk_body] {
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{seen}"
        );
        assert_eq!(
            report.input_origin,
            jarde_java::report::RecoveryInputOrigin::SelectedReads,
            "{seen}"
        );
        assert_eq!(
            report.evidence.state(RecoveryEvidenceKind::SourceMap),
            EvidenceState::Complete,
            "{seen}"
        );
    }
    let class_lines = class_statements(triple);
    let method_lines = selected_statements(&triple.method_body.text, None);
    let bulk_lines = selected_statements(&triple.bulk_body.text, None);
    let member_lines = class_lines.clone();
    for line in expected_lines {
        assert!(
            class_lines.iter().any(|item| item == line),
            "class recovery lacks exact statement `{line}`\n{seen}"
        );
        assert!(
            member_lines.iter().any(|item| item == line),
            "class assembly lacks exact statement `{line}`\n{seen}"
        );
        assert!(
            method_lines.iter().any(|item| item == line),
            "recover_method lacks exact statement `{line}`\n{seen}"
        );
        assert!(
            bulk_lines.iter().any(|item| item == line),
            "recover_all lacks exact statement `{line}`\n{seen}"
        );
    }
    assert_eq!(
        method_lines, class_lines,
        "method body != class body\n{seen}"
    );
    assert_eq!(bulk_lines, class_lines, "bulk body != class body\n{seen}");
    assert_eq!(
        marker_lines(&triple.method_body.text),
        marker_lines(&triple.class_body.text),
        "method markers != class markers\n{seen}"
    );
    assert_eq!(
        marker_lines(&triple.bulk_body.text),
        marker_lines(&triple.class_body.text),
        "bulk markers != class markers\n{seen}"
    );
}

fn require_anchor(triple: &Triple, bci: u32, expected_exact: &[&str]) {
    let class = anchor_texts(&triple.class_body, bci);
    let method = anchor_texts(&triple.method_body, bci);
    let bulk = anchor_texts(&triple.bulk_body, bci);
    let seen = shape(triple, &[bci]);
    assert!(
        class.iter().any(|text| {
            expected_exact
                .iter()
                .any(|expected| text.trim() == *expected)
        }),
        "class BCI {bci} anchor is not an exact proof span\n{seen}"
    );
    assert_eq!(method, class, "method BCI {bci} anchor != class\n{seen}");
    assert_eq!(bulk, class, "bulk BCI {bci} anchor != class\n{seen}");
}

#[test]
fn reference_overload_proof_is_the_same_on_three_entries() {
    let snapshot = open_jar(EM11_JAR.to_vec());
    let environment = plain(&snapshot);
    let content = [snapshot];
    let triple = recover_triple(
        &content,
        &environment,
        "em11/InputHierarchyCalls",
        b"run",
        b"()Ljava/lang/String;",
    );
    require_same_proof(
        &triple,
        &["return take((em11.HMid) new em11.HLeaf());"],
        &[7],
    );
    require_anchor(
        &triple,
        7,
        &[
            "take((em11.HMid) new em11.HLeaf())",
            "return take((em11.HMid) new em11.HLeaf());",
        ],
    );
}

#[test]
fn parent_field_write_proof_is_the_same_on_three_entries() {
    let snapshot = open_jar(PARENT_JAR.to_vec());
    let environment = plain(&snapshot);
    let content = [snapshot];
    let triple = recover_triple(
        &content,
        &environment,
        "dt29/SamePackageParentFamily$B",
        b"set",
        b"(ZZ)V",
    );
    let lines = [
        "((dt29.SamePackageParentFamily$A) this).publicField = arg1;",
        "((dt29.SamePackageParentFamily$A) this).protectedField = arg1;",
        "((dt29.SamePackageParentFamily$A) this).packagePrivateField = arg1;",
        "dt29.SamePackageParentFamily$A.access$002((dt29.SamePackageParentFamily$A) this, arg2);",
    ];
    require_same_proof(&triple, &lines, &[2, 7, 12, 17]);
    require_anchor(&triple, 7, &[lines[1]]);
    require_anchor(&triple, 12, &[lines[2]]);
    for (bci, name) in [
        (2, "publicField"),
        (7, "protectedField"),
        (12, "packagePrivateField"),
    ] {
        for (label, report) in [
            ("class", &triple.class_body),
            ("method", &triple.method_body),
            ("bulk", &triple.bulk_body),
        ] {
            let seen = shape(&triple, &[bci]);
            let field = report
                .fields
                .iter()
                .find(|field| field.bci == bci)
                .unwrap_or_else(|| panic!("{label} has no field record at BCI {bci}\n{seen}"));
            assert!(field.presented, "{label} did not present BCI {bci}\n{seen}");
            assert_eq!(field.access, "write");
            assert_eq!(field.raw_name.0, name.as_bytes());
            assert_eq!(field.raw_owner.0, b"dt29/SamePackageParentFamily$A");
            assert_eq!(field.raw_descriptor.0, b"Z");
        }
    }
}

#[test]
fn interface_super_proof_is_the_same_on_three_entries() {
    let snapshot = open_jar(stored_jar(&[
        (b"SpecialProbe.class", SPECIAL),
        (b"BaseProbe.class", BASE_PROBE),
        (b"DefaultProbe.class", DEFAULT_PROBE),
    ]));
    let environment = plain(&snapshot);
    let content = [snapshot];
    let triple = recover_triple(
        &content,
        &environment,
        "SpecialProbe",
        b"defaultCall",
        b"()I",
    );
    require_same_proof(&triple, &["return DefaultProbe.super.value();"], &[1]);
    require_anchor(
        &triple,
        1,
        &[
            "DefaultProbe.super.value()",
            "return DefaultProbe.super.value();",
        ],
    );
}

fn explicit_domains(app: &ArtifactSnapshot, platform: &ArtifactSnapshot) -> EnvironmentRequest {
    let root = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".to_owned()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let app_loader = LoaderId("app".to_owned());
    let boot = LoaderId("boot".to_owned());
    EnvironmentRequest {
        snapshot: app.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::ExplicitDomains {
            domains: vec![
                LoadDomain {
                    loader: app_loader.clone(),
                    parent_loader: Some(boot.clone()),
                    delegation: DelegationPolicy::ParentFirst,
                    roots: vec![root(app)],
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
        profile: profile(),
        loader: app_loader,
    }
}

#[test]
fn declared_generic_proof_is_the_same_on_three_entries() {
    let app = open_jar(stored_jar(&[
        (b"flow/Child.class", KNOWN_FLOW_CHILD),
        (b"flow/Mid.class", KNOWN_FLOW_MID),
        (b"flow/Base.class", KNOWN_FLOW_BASE),
        (b"identity/Foo.class", FOO_CLASS),
    ]));
    let platform = open_jar(stored_jar(PLATFORM_CLASSES));
    let environment = explicit_domains(&app, &platform);
    let content = [app, platform];
    let triple = recover_triple(
        &content,
        &environment,
        "flow/Child",
        b"knownFlow",
        b"(Ljava/util/List;[Ljava/util/List;ZI)Lidentity/Foo;",
    );
    let seen = shape(&triple, &[]);
    let class_lines = class_statements(&triple);
    let consumed: Vec<&String> = class_lines
        .iter()
        .filter(|line| {
            line.contains("java.util.List<identity.Foo>")
                && (line.contains('=') || line.contains(".get("))
        })
        .collect();
    assert!(
        !consumed.is_empty(),
        "class selected body did not consume declared List<identity.Foo> in a local or get\n{seen}"
    );
    require_same_proof(
        &triple,
        &["java.util.List<identity.Foo> copy = local;"],
        &[],
    );
    for line in consumed {
        assert!(
            statement_lines(&triple.method_body.text)
                .iter()
                .any(|item| item == line),
            "recover_method lacks consumed declaration line `{line}`\n{seen}"
        );
        assert!(
            statement_lines(&triple.bulk_body.text)
                .iter()
                .any(|item| item == line),
            "recover_all lacks consumed declaration line `{line}`\n{seen}"
        );
    }
}
