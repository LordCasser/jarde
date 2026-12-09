use super::*;
use jarde_java::class_unit::GenericSignatureDisposition;
use jarde_java::class_unit::channels::source_proof::{Placed, artifact, block_member};

const ACC_STATIC: u16 = 0x0008;

fn unlimited_annotation_test_limits() -> crate::Limits {
    crate::Limits {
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

fn cb_physical_method() -> ClassSourceMethod {
    use crate::*;
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(
            ArtifactInput::bytes(
                include_bytes!(
                    "../../../tests/fixtures/s1-lambda-handle-names/helper-inline-dash.jar"
                )
                .to_vec(),
            ),
            &mut budget,
        )
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Subject"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".into()),
        },
    };
    let OperationOutcome::Performed(class) = engine
        .class_source_with_evidence(
            &[snapshot],
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    else {
        panic!("class source did not run")
    };
    class
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .unwrap()
        .clone()
}

#[test]
fn cb_anonymous_placement_domains_preserve_distinct_eligibility() {
    let mut base = cb_physical_method();
    base.markers.clear();
    base.item.access_flags &= !(ACC_STATIC | 0x0040 | 0x1000);
    base.declaration = Some("public Object run()".into());
    let body = "        return null;\n";
    assert!(base.anonymous_projection_text(body).is_some());
    for flag in [ACC_STATIC, 0x0040, 0x1000] {
        let mut method = base.clone();
        method.item.access_flags |= flag;
        assert!(method.anonymous_projection_text(body).is_none());
        assert!(method.anonymous_return_projection_text(body).is_some());
    }
    for variant in 0..6 {
        let mut method = base.clone();
        match variant {
            0 => method.markers.push("// refusal".into()),
            1 => method.parameter_annotations.refusals.push("refusal".into()),
            2 => method
                .parameter_annotations
                .uses_by_position
                .push(vec!["@P".into()]),
            3 => method.type_annotations.refusals.push("refusal".into()),
            4 => method.type_annotations.return_uses.push("@T".into()),
            _ => method.outcome = ClassSourceOutcome::NoBody,
        }
        assert!(
            method.anonymous_projection_text(body).is_none(),
            "{variant}"
        );
        assert!(
            method.anonymous_return_projection_text(body).is_none(),
            "{variant}"
        );
        // The ordinary body writer has no recovered/strict-anonymous eligibility gate.
        assert!(
            method
                .projected_body_method_text("{\n    return null;\n}\n", None, &[])
                .is_some()
        );
    }
}

#[test]
fn cb_body_writer_and_span_keep_markers_annotations_and_declaration_gate() {
    let mut method = cb_physical_method();
    assert!(method.has_only_explanation_marker());
    method.annotations.uses.push("@名".into());
    let body = "// envelope\n{\n    return \"𐐀\";\n}\n";
    let markers = ["// derived 名".to_string()];
    let text = method
        .projected_body_method_text(body, Some("Object 名()"), &markers)
        .unwrap();
    assert!(text.starts_with("    @名\n    Object 名() {\n"));
    assert!(text.contains("// derived 名"));
    assert!(!text.contains("produced no statement"));
    let at = body.find('𐐀').unwrap();
    let mapped = method
        .projected_body_span(body, Some("Object 名()"), &markers, at, at + 4)
        .unwrap();
    assert_eq!(&text[mapped.0..mapped.1], "𐐀");
    for (start, end) in [(at + 1, at + 4), (at, at), (0, body.len())] {
        assert!(
            method
                .projected_body_span(body, None, &markers, start, end)
                .is_none()
        );
    }
    assert!(
        method
            .projected_body_method_text("not an artifact", None, &[])
            .is_none()
    );
    method.declaration = None;
    assert!(
        method
            .projected_body_method_text(body, Some("Object 名()"), &markers)
            .is_none()
    );
    assert!(
        method
            .projected_body_span(body, Some("Object 名()"), &markers, at, at + 4)
            .is_none()
    );
}

#[test]
fn physical_explanation_marker_preserves_exact_body_matching_and_projected_spans() {
    use crate::*;
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(
            ArtifactInput::bytes(
                include_bytes!(
                    "../../../tests/fixtures/s1-lambda-handle-names/helper-inline-dash.jar"
                )
                .to_vec(),
            ),
            &mut budget,
        )
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Subject"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".into()),
        },
    };
    let OperationOutcome::Performed(class) = engine
        .class_source_with_evidence(
            &[snapshot],
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    else {
        panic!("class source did not run")
    };
    let method = class
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .unwrap();
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("missing method")
    };
    assert!(method.has_only_explanation_marker());
    assert!(method.matches_current_text(&report.text));
    let mut changed = method.clone();
    changed.text = changed.text.replace("@bytecode 0 5", "@bytecode 0");
    assert!(!changed.matches_current_text(&report.text));
    changed = method.clone();
    changed.markers.push("// jarde: another projection".into());
    changed.text = block_member(
        changed.declaration.as_deref().unwrap(),
        Placed::Block(artifact(&report.text).unwrap()),
        &changed.markers,
    );
    assert!(!changed.matches_current_text(&report.text));
    assert!(
        !changed
            .matches_declared_projection_input(
                GenericSignatureDisposition::Projected,
                None,
                &mut Budget::new(unlimited_annotation_test_limits())
            )
            .unwrap(),
        "a forged generic flag cannot admit explanation-only text with an extra marker"
    );
    let notes = ["// jarde: derived body".to_string()];
    let placed = method
        .projected_body_method_text(&report.text, None, &notes)
        .unwrap();
    assert!(!placed.contains("produced no statement"));
    let start = report.text.find("@bytecode").unwrap();
    let end = start + "@bytecode 0 5".len();
    let (from, to) = method
        .projected_body_span(&report.text, None, &notes, start, end)
        .unwrap();
    assert_eq!(&placed[from..to], &report.text[start..end]);
}
