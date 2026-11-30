use super::*;
use jarde_java::class_unit::plan::PairedSpan;
use jarde_java::report::GenericConstructorFieldWrite;

/// Apply the paired spans to the baseline the way the plan checks them: every gap outside
/// the spans must equal the staged text's gap byte for byte, and the result is the staged
/// text itself.
fn applied(baseline: &str, staged: &str, spans: &[PairedSpan]) -> String {
    let mut out = String::new();
    let (mut old, mut new) = (0, 0);
    for span in spans {
        assert!(
            span.old.start >= old && span.new.start >= new,
            "overlap: {spans:?}"
        );
        assert_eq!(
            &baseline[old..span.old.start],
            &staged[new..span.new.start],
            "gap before {span:?}"
        );
        out.push_str(&baseline[old..span.old.start]);
        out.push_str(&staged[span.new.clone()]);
        old = span.old.end;
        new = span.new.end;
    }
    assert_eq!(&baseline[old..], &staged[new..], "gap after the last span");
    out.push_str(&staged[new..]);
    out
}

/// One root body after its header and field, in the writer's grammar: every method ends
/// in a newline and exactly one blank line separates consecutive items. Returns the text
/// without the closing brace, each row's recorded range (separator excluded) and the
/// cursor before the child group.
fn body(rows: &[(u64, &str)]) -> (String, Vec<(u64, std::ops::Range<usize>)>, usize) {
    let mut out = String::from("class R {\n    int f;\n");
    let mut ranges = Vec::new();
    for (row, text) in rows {
        out.push('\n');
        let start = out.len();
        out.push_str(text);
        ranges.push((*row, start..out.len()));
    }
    let cursor = out.len();
    (out, ranges, cursor)
}

#[test]
fn member_family_paired_spans_bridge_runs_stay_verbatim() {
    let a = "    void a() {}\n";
    let b = "    void b() {}\n";
    let c = "    void c() {}\n";
    let a2 = "    void a() { rewritten(); }\n";
    // The field stays, so the child group begins with its separator.
    let child = "\n    static class M {\n    }\n";
    let (mut baseline, baseline_rows, baseline_group) = body(&[(0, a), (1, b), (2, c)]);
    baseline.push_str("}\n");
    // The rows recorded for the staged text are only meaningful through the spans, so each
    // case rebuilds the staged text with the same writer grammar and checks the spans
    // against it: verbatim gaps and the exact expected vector.
    let case = |rows: &[(u64, &str)]| {
        let (prefix, staged_rows, group_start) = body(rows);
        let staged = format!("{prefix}{child}}}\n");
        let group = group_start..staged.len() - 2;
        let spans = member_family_paired_spans(
            &[],
            &baseline_rows,
            &staged_rows,
            baseline_group,
            &group,
            None,
        );
        assert_eq!(applied(&baseline, &staged, &spans), staged, "{spans:?}");
        spans
    };
    let group = |new: std::ops::Range<usize>| PairedSpan {
        old: baseline_group..baseline_group,
        new,
    };
    let removed = |old: std::ops::Range<usize>, at: usize| PairedSpan { old, new: at..at };
    // Pure insertion: the child group alone.
    let (_, _, group_start) = body(&[(0, a), (1, b), (2, c)]);
    assert_eq!(
        case(&[(0, a), (1, b), (2, c)]),
        vec![group(group_start..group_start + child.len())]
    );
    // A leading run keeps the field's separator through the first survivor's separator.
    let (prefix, rows, _) = body(&[(1, b), (2, c)]);
    assert_eq!(
        case(&[(1, b), (2, c)]),
        vec![
            removed(
                baseline_rows[0].1.start..baseline_rows[1].1.start,
                rows[0].1.start
            ),
            group(prefix.len()..prefix.len() + child.len())
        ]
    );
    // An interior run keeps the next method's separator.
    let (prefix, rows, _) = body(&[(0, a), (2, c)]);
    assert_eq!(
        case(&[(0, a), (2, c)]),
        vec![
            removed(
                baseline_rows[0].1.end..baseline_rows[1].1.end,
                rows[0].1.end
            ),
            group(prefix.len()..prefix.len() + child.len())
        ]
    );
    // Consecutive omissions after a survivor form one terminal run.
    let (prefix, rows, _) = body(&[(0, a)]);
    assert_eq!(
        case(&[(0, a)]),
        vec![
            removed(
                baseline_rows[0].1.end..baseline_rows[2].1.end,
                rows[0].1.end
            ),
            group(prefix.len()..prefix.len() + child.len())
        ]
    );
    // A rewritten survivor followed by an omitted neighbour: its pair comes first and the
    // run is empty at its staged end, never overlapping it.
    let (prefix, rows, _) = body(&[(0, a2), (2, c)]);
    let root_methods = vec![MemberFamilyMethodText {
        index: 0,
        text: a2.to_owned(),
        derived: Vec::new(),
    }];
    let staged = format!("{prefix}{child}}}\n");
    let spans = member_family_paired_spans(
        &root_methods,
        &baseline_rows,
        &rows,
        baseline_group,
        &(prefix.len()..staged.len() - 2),
        None,
    );
    assert_eq!(
        spans,
        vec![
            PairedSpan {
                old: baseline_rows[0].1.clone(),
                new: rows[0].1.clone()
            },
            removed(
                baseline_rows[0].1.end..baseline_rows[1].1.end,
                rows[0].1.end
            ),
            group(prefix.len()..prefix.len() + child.len())
        ]
    );
    assert_eq!(applied(&baseline, &staged, &spans), staged);
    // Every method omitted with the field visible: the run is the field's separator and
    // all methods, empty where the staged child group starts.
    let (prefix, _, _) = body(&[]);
    assert_eq!(
        case(&[]),
        vec![
            removed(prefix.len()..baseline_group, prefix.len()),
            group(prefix.len()..prefix.len() + child.len())
        ]
    );
    // Every method hidden after a wider staged field. Rows are recorded in initializer
    // emission order, not table order: physical row 1 follows row 5. Only the staged row
    // whose recorded text changed pairs. The omitted run starts at the baseline cursor
    // before methods and is empty at the later staged cursor.
    let header = "class R {\n";
    let old_keep = "    int keep;\n";
    let old_change = "    int f;\n";
    let new_change = "    int renamed;\n";
    assert_ne!(old_change.len(), new_change.len());
    let methods = format!("\n{a}\n{b}");
    let baseline_text = format!("{header}{old_keep}\n{old_change}{methods}}}\n");
    let keep_old = header.len()..header.len() + old_keep.len();
    let change_old = keep_old.end + 1..keep_old.end + 1 + old_change.len();
    let old_before = change_old.end;
    let baseline_end = baseline_text.len() - 2;
    let keep_new = keep_old.clone();
    let change_new = keep_new.end + 1..keep_new.end + 1 + new_change.len();
    let new_before = change_new.end;
    assert_ne!(old_before, new_before);
    let staged_text = format!("{header}{old_keep}\n{new_change}{child}}}\n");
    let group_range = new_before..staged_text.len() - 2;
    let spans = member_fold_writer_spans(
        &baseline_text,
        &staged_text,
        &[MemberFamilyMethodText {
            index: 1,
            text: new_change.to_owned(),
            derived: Vec::new(),
        }],
        &[],
        &RecordedRootBody {
            fields: vec![(5, keep_old), (1, change_old.clone())],
            methods: baseline_rows,
            before_methods: Some(old_before),
        },
        &RecordedRootBody {
            fields: vec![(5, keep_new), (1, change_new.clone())],
            methods: Vec::new(),
            before_methods: Some(new_before),
        },
        baseline_end,
        &group_range,
    );
    assert_eq!(
        spans,
        vec![
            PairedSpan {
                old: change_old,
                new: change_new,
            },
            removed(old_before..baseline_end, new_before),
            PairedSpan {
                old: baseline_end..baseline_end,
                new: group_range,
            },
        ]
    );
    assert_eq!(applied(&baseline_text, &staged_text, &spans), staged_text);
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
fn cb_return_and_current_prefix_ranges_are_exact_utf8() {
    let mut method = cb_physical_method();
    method.markers.clear();
    method.declaration = Some("public Object run()".into());
    let expression = "new Object() { String 名 = \"𐐀\"; }";
    let text = format!("        return {expression};\n");
    let from = text.find(expression).unwrap();
    let body = jarde_java::report::ClassSourceAnonymousReturn {
        text,
        expression_range: from..from + expression.len(),
    };
    let anchor = MemberFamilyPhysicalAnchor::ClassDefinition {
        definition: method.item.identity.owner.clone(),
    };
    let placed = method
        .anonymous_return_projection(&body, vec![anchor.clone()])
        .unwrap();
    assert_eq!(placed.index, method.item.index);
    assert_eq!(
        &placed.text[placed.derived[0].start..placed.derived[0].end],
        expression
    );
    assert_eq!(placed.derived[0].anchors, vec![anchor.clone()]);
    let prefix = "    // generic Signature refusal\n    public Object run() {\n";
    method.text = format!("{prefix}        old();\n    }}\n");
    method.markers.push("// generic Signature refusal".into());
    method.parameter_annotations.refusals.push("refusal".into());
    let original = method.clone();
    assert!(method.anonymous_return_projection(&body, vec![]).is_none());
    let placed = method
        .projected_statements_method_text(&body, vec![anchor.clone()])
        .unwrap();
    assert!(placed.text.starts_with(prefix));
    assert_eq!(
        &placed.text[placed.derived[0].start..placed.derived[0].end],
        expression
    );
    assert_eq!(placed.derived[0].anchors, vec![anchor]);
    for range in [
        from..from,
        0..usize::MAX,
        body.text.find('𐐀').unwrap() + 1..body.text.find('𐐀').unwrap() + 4,
    ] {
        let mut bad = body.clone();
        bad.expression_range = range;
        assert!(
            method
                .projected_statements_method_text(&bad, vec![])
                .is_none()
        );
        let mut strict = method.clone();
        strict.markers.clear();
        strict.parameter_annotations.refusals.clear();
        assert!(strict.anonymous_return_projection(&bad, vec![]).is_none());
    }
    assert_eq!(method, original);
    method.text.push_str("    public Object run() {\n");
    let placed = method
        .projected_statements_method_text(&body, vec![])
        .unwrap();
    assert!(placed.text.starts_with(prefix));
    assert_eq!(
        &placed.text[placed.derived[0].start..placed.derived[0].end],
        expression
    );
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

#[test]
fn member_descriptor_type_tokens_do_not_rewrite_enclosing_prefixes() {
    let physical = "p.𐐀pkg.Outer$Inner";
    let source = "p.𐐀pkg.Outer.Inner";
    let declaration =
        "public static p.𐐀pkg.Outer$Inner make(p.𐐀pkg.Outer outer, p.𐐀pkg.Outer[][] rest)";
    let (projected, count) = replace_java_type_token(declaration, physical, source);
    assert_eq!(count, 1);
    assert_eq!(replace_java_type_token(&projected, source, source).1, 1);
    assert_eq!(
        replace_java_type_token(&projected, "p.𐐀pkg.Outer", "p.𐐀pkg.Outer").1,
        2
    );
    for outside in [
        "𐐀p.𐐀pkg.Outer$Inner",
        "p.𐐀pkg.Outer$InnerExtra",
        "other.p.𐐀pkg.Outer$Inner",
    ] {
        assert_eq!(
            replace_java_type_token(outside, physical, source),
            (outside.to_owned(), 0)
        );
    }
    assert_eq!(
        descriptor_component_base("p.𐐀pkg.Outer[][]"),
        "p.𐐀pkg.Outer"
    );
    assert_eq!(
        replace_java_type_token("p.𐐀pkg.Outer... rest", "p.𐐀pkg.Outer", "Outer"),
        ("Outer... rest".to_owned(), 1)
    );
    assert_eq!(
        replace_java_type_token("p.𐐀pkg.Outer...Extra", "p.𐐀pkg.Outer", "Outer"),
        ("p.𐐀pkg.Outer...Extra".to_owned(), 0)
    );
}

#[test]
fn binary_pool_class_spelling_uses_mutf8_for_package_and_member_segments() {
    for (raw, expected) in [
        ("p/𐐀pkg/Outer$Inner", "p.𐐀pkg.Outer$Inner"),
        ("p/𐐀Outer$𐐀Inner", "p.𐐀Outer$𐐀Inner"),
        ("p/Lfoo", "p.Lfoo"),
        ("p/_", "p._"),
    ] {
        assert_eq!(
            binary_pool_class_name(&JvmBytes::from_unicode(raw).0).unwrap(),
            expected
        );
    }
    for raw in [
        JvmBytes::from_unicode("p/😀"),
        JvmBytes::from_unicode("p/Outer;Inner"),
        JvmBytes(vec![b'p', b'/', 0xed, 0xa0, 0x80]),
        JvmBytes(vec![b'p', b'/', 0xf0, 0x90, 0x90, 0x80]),
    ] {
        assert!(binary_pool_class_name(&raw.0).is_err(), "{raw:?}");
    }
}

const ARRAY_RETURN_CLASS: &[u8] = include_bytes!(
    "../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac8/classes/Main.class"
);

struct MissingHeaders {
    loader: jarde_reader::view::LoaderId,
}

impl jarde_java::class_unit::channels::source_proof::RecoveryHeaders for MissingHeaders {
    type Error = jarde_reader::error::Error;

    fn caller_loader(&self) -> &jarde_reader::view::LoaderId {
        &self.loader
    }

    fn selected_from(
        &mut self,
        _initiating_loader: &jarde_reader::view::LoaderId,
        _owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<
        jarde_java::class_unit::channels::source_proof::DependencyResult<
            jarde_java::class_unit::channels::source_proof::ReferenceClassHeader,
        >,
        Self::Error,
    > {
        budget.poll()?;
        Ok(jarde_java::class_unit::channels::source_proof::DependencyResult::Missing)
    }

    fn platform_unprovided(
        &mut self,
        _owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<bool, Self::Error> {
        budget.poll()?;
        Ok(true)
    }
}

const MEMBER_ANNOTATION_TARGET: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/member-annotation-uses/generated/original/MemberTagged.class"
);

#[test]
fn raw_receiver_assignment_uses_java_reference_and_array_erasure_rules() {
    let java_release = 8;
    for (source, target) in [
        (
            b"Ljava/lang/String;".as_slice(),
            b"Ljava/lang/Object;".as_slice(),
        ),
        (
            b"[Ljava/lang/String;".as_slice(),
            b"[Ljava/lang/Object;".as_slice(),
        ),
        (
            b"[[Ljava/lang/String;".as_slice(),
            b"[[Ljava/lang/Object;".as_slice(),
        ),
        (b"[I".as_slice(), b"Ljava/lang/Object;".as_slice()),
        (
            b"[[Ljava/lang/Object;".as_slice(),
            b"[Ljava/lang/Object;".as_slice(),
        ),
        (b"[[I".as_slice(), b"[Ljava/lang/Object;".as_slice()),
        (b"[I".as_slice(), b"Ljava/lang/Cloneable;".as_slice()),
    ] {
        assert!(descriptor_reference_assignable(
            source,
            target,
            java_release
        ));
    }
    for (source, target) in [
        (b"[I".as_slice(), b"[Ljava/lang/Object;".as_slice()),
        (b"[I".as_slice(), b"[J".as_slice()),
        (
            b"[Ljava/lang/Object;".as_slice(),
            b"[Ljava/lang/Number;".as_slice(),
        ),
    ] {
        assert!(!descriptor_reference_assignable(
            source,
            target,
            java_release
        ));
    }
}

#[test]
fn raw_receiver_type_proof_propagates_budget_and_cancellation() {
    let method = generic_void_probe().0.item.identity;
    let use_site = SameClassFieldUse {
        caller: "set".to_owned(),
        physical_method: method.clone(),
        bci: 12,
        opcode: 0xb5,
        owner: b"probe/Bound".to_vec(),
        name: b"value".to_vec(),
        descriptor: b"Ljava/lang/Object;".to_vec(),
        read_expressible: None,
        write_source: Some(SameClassFieldWriteSource::Null),
        receiver_source: Some(SameClassFieldReceiverSource::Parameter { slot: 0 }),
        source_complete: true,
    };
    let published = [SameClassPublishedMethodParameters {
        method,
        parameter_slots: vec![0],
        descriptor_parameters: vec![b"Lprobe/Bound;".to_vec()],
        generic_parameters: None,
        method_type_parameters: Vec::new(),
    }];

    assert!(
        raw_field_receiver_source(
            &use_site,
            b"probe/Bound",
            true,
            &published,
            &mut Budget::new(unlimited_annotation_test_limits()),
        )
        .expect("a published generic class can have a raw formal")
    );
    assert!(
        !raw_field_receiver_source(
            &use_site,
            b"probe/Bound",
            false,
            &published,
            &mut Budget::new(unlimited_annotation_test_limits()),
        )
        .expect("an ordinary nongeneric class reference is not a raw type")
    );

    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 0;
    let mut budget = Budget::new(limits);
    assert!(matches!(
        raw_field_receiver_source(&use_site, b"probe/Bound", true, &published, &mut budget),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AnalysisSteps,
            ..
        })
    ));

    let cancellation = crate::CancellationToken::new();
    cancellation.cancel();
    let mut budget =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancellation);
    assert!(matches!(
        raw_field_receiver_source(&use_site, b"probe/Bound", true, &published, &mut budget),
        Err(Error::Cancelled { .. })
    ));
}

fn unlimited_annotation_test_limits() -> Limits {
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

fn array_return_projection_probe() -> (ClassSourceMethod, MemberAttributes, GenericReturnCandidate)
{
    let mut setup_budget = Budget::new(unlimited_annotation_test_limits());
    let snapshot = jarde_reader::artifact::ArtifactSnapshot::open(
        jarde_reader::artifact::ArtifactInput::bytes(ARRAY_RETURN_CLASS.to_vec()),
        &mut setup_budget,
    )
    .expect("the direct-array class opens");
    let domain = jarde_reader::view::LoadDomain {
        loader: jarde_reader::view::LoaderId("app".to_owned()),
        parent_loader: None,
        delegation: jarde_reader::view::DelegationPolicy::ParentFirst,
        roots: vec![jarde_reader::view::LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: jarde_reader::view::ModuleMode::ClassPath,
        external_override: jarde_reader::view::RuntimeUncertainty::None,
        runtime_transformation: jarde_reader::view::RuntimeUncertainty::None,
    };
    let method = PhysicalMethodId {
        owner: jarde_reader::model::PhysicalDefinitionId {
            location: jarde_reader::model::PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: jarde_reader::model::ClassBytesId {
                digest: jarde_reader::model::Digest(
                    blake3::hash(ARRAY_RETURN_CLASS).to_hex().to_string(),
                ),
                length: u64::try_from(ARRAY_RETURN_CLASS.len()).expect("fixture length fits"),
            },
            variant: jarde_reader::model::PhysicalVariant::Base,
        },
        name: jarde_reader::model::JvmBytes(b"collectionGridDirect".to_vec()),
        descriptor: jarde_reader::model::JvmBytes(b"()[[Ljava/util/Collection;".to_vec()),
    };
    let analysis_request = jarde_jvm::ir::MethodAnalysisRequest {
        environment: jarde_jvm::environment::ResolutionEnvironment {
            runtime: jarde_reader::view::RuntimeView {
                physical: jarde_reader::view::PhysicalView {
                    snapshot: snapshot.id().clone(),
                    scope: jarde_reader::view::PhysicalScope::SnapshotAll,
                },
                profile: jarde_reader::view::RuntimeProfile {
                    java_release: 8,
                    multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                    layout: jarde_reader::view::LayoutMode::Generic,
                },
                load_domain: domain.clone(),
            },
            domains: vec![domain],
            providers: Vec::new(),
        },
        method: method.clone(),
        stages: jarde_jvm::ir::AnalysisStage::ALL.to_vec(),
    };
    let analysis = jarde_jvm::engine::analyze_method_ir(
        std::slice::from_ref(&snapshot),
        &analysis_request,
        &mut setup_budget,
    )
    .expect("the physical array method analyzes");
    let recovery_facts = jarde_java::RecoveryFacts::new(
        jarde_java::MethodFacts::new("collectionGridDirect", "()[[Ljava/util/Collection;", 0)
            .with_access_flags(0x0009)
            .with_declaring_class(jarde_java::DeclaringClass::new("Main", 0x0021)),
    );
    let request = jarde_java::RecoveryRequest::new(
        analysis.ir(),
        &recovery_facts,
        jarde_java::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    );
    let reference_relations =
        jarde_java::class_unit::channels::source_proof::prove_reference_relations(
            &analysis_request,
            analysis.ir(),
            &mut MissingHeaders {
                loader: analysis_request
                    .environment
                    .runtime
                    .load_domain
                    .loader
                    .clone(),
            },
            &mut setup_budget,
        )
        .expect("the direct-array reference relation walk completes");
    let request = request.with_reference_relations(&reference_relations);
    let mut recovery_budget = Budget::new(unlimited_annotation_test_limits());
    let recovered = jarde_java::report::recover_for_class_source(
        &request,
        &mut recovery_budget,
        jarde_java::report::ClassSourceOptions {
            prove_generic_return: true,
            ast_retention: jarde_java::report::ClassSourceAstRetention::All,

            ..Default::default()
        },
        None,
    );
    let candidate = recovered
        .candidates
        .generic_return
        .clone()
        .expect("the frozen complete body supplies an array candidate");
    assert!(matches!(
        candidate.value,
        GenericReturnValue::ArrayCreation { .. }
    ));
    let jvm_string = |value: &[u8]| {
        let text = std::str::from_utf8(value).expect("probe strings are ASCII");
        serde_json::from_value(serde_json::json!({
            "raw": value,
            "utf16": value.iter().map(|byte| u16::from(*byte)).collect::<Vec<_>>(),
            "escaped": text,
        }))
        .expect("valid probe JVM string")
    };
    let descriptor_bytes = method.descriptor.0.clone();
    let item = MethodItem {
        index: 0,
        identity: method,
        name: jvm_string(b"collectionGridDirect"),
        descriptor: jvm_string(&descriptor_bytes),
        access_flags: 0x0009,
        body: crate::facade::MemberBodyEvidence::CodeAttribute {
            content_span: jarde_reader::model::ByteSpan::new(0, 0),
        },
    };
    let spelled = Spelled {
        declaration: Some(
            "public static java.util.Collection[][] collectionGridDirect()".to_owned(),
        ),
        marker: None,
        annotations: MemberAnnotationUses::default(),
        parameter_annotations: ParameterAnnotationUses::default(),
        type_annotations: TypeAnnotationUses::default(),
    };
    let run_facts = ClassSourceRunFacts {
        execution: recovered.report.execution.clone(),
        diagnostics: u64::try_from(recovered.report.diagnostics.len())
            .expect("diagnostic count fits"),
    };
    let record = ClassSourceMethod::recovered(item, spelled, Box::new(recovered.report), run_facts);
    let attributes = MemberAttributes {
        default: None,
        throws: Vec::new(),
        throws_raw: Vec::new(),
        parameters: None,
    };
    (record, attributes, candidate)
}

fn generic_void_probe() -> (
    ClassSourceMethod,
    MemberAttributes,
    jarde_reader::signature::MethodSignature,
    GenericReturnCandidate,
    Vec<jarde_reader::signature::TypeParameterErasure>,
) {
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalVariant, SnapshotId,
    };
    use jarde_reader::signature::{ClassType, ClassTypeSegment, SignatureType, TypeParameter};

    let owner = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: SnapshotId("void-generic-probe".to_owned()),
        },
        class_bytes: ClassBytesId {
            digest: Digest("void-generic-probe".to_owned()),
            length: 0,
        },
        variant: PhysicalVariant::Base,
    };
    let descriptor_bytes = b"(Lprobe/Bound;Z)V".to_vec();
    let jvm_string = |value: &[u8]| {
        let text = std::str::from_utf8(value).expect("probe strings are ASCII");
        serde_json::from_value(serde_json::json!({
            "raw": value,
            "utf16": value.iter().map(|byte| u16::from(*byte)).collect::<Vec<_>>(),
            "escaped": text,
        }))
        .expect("valid probe JVM string")
    };
    let name: JvmString = jvm_string(b"set");
    let descriptor: JvmString = jvm_string(&descriptor_bytes);
    let method = MethodItem {
        index: 0,
        identity: PhysicalMethodId {
            owner,
            name: JvmBytes(b"set".to_vec()),
            descriptor: JvmBytes(descriptor_bytes.clone()),
        },
        name,
        descriptor,
        access_flags: ACC_PUBLIC,
        body: crate::facade::MemberBodyEvidence::CodeAttribute {
            content_span: jarde_reader::model::ByteSpan::new(0, 0),
        },
    };
    let record = ClassSourceMethod {
        item: method,
        no_body_kind: None,
        declaration: Some("public void set(probe.Bound arg1, boolean arg2)".to_owned()),
        annotations: MemberAnnotationUses::default(),
        parameter_annotations: ParameterAnnotationUses::default(),
        type_annotations: TypeAnnotationUses::default(),
        text: "    public void set(probe.Bound arg1, boolean arg2) { }\n".to_owned(),
        markers: Vec::new(),
        outcome: ClassSourceOutcome::NoBody,
    };
    let attributes = MemberAttributes {
        default: None,
        throws: Vec::new(),
        throws_raw: Vec::new(),
        parameters: None,
    };
    let parsed = jarde_reader::signature::MethodSignature {
        type_parameters: vec![TypeParameter {
            name: b"T".to_vec(),
            class_bound: Some(SignatureType::Class(ClassType {
                segments: vec![ClassTypeSegment {
                    binary_name: b"probe/Bound".to_vec(),
                    arguments: Vec::new(),
                }],
            })),
            interface_bounds: Vec::new(),
        }],
        parameters: vec![
            SignatureType::TypeVariable(b"T".to_vec()),
            SignatureType::Base(b'Z'),
        ],
        result: None,
        throws: Vec::new(),
    };
    let candidate = GenericReturnCandidate {
        #[cfg(feature = "test-support")]
        observation: jarde_java::observation::Token::candidate(),
        parameters: vec![(1, "arg1".to_owned()), (2, "arg2".to_owned())],
        value: GenericReturnValue::CompleteBody {
            result_type: None,
            unread_parameter_slots: vec![],
            parameter_read_bcis: vec![],
            parameter_receiver_calls: vec![],
        },
    };
    let erasures = vec![jarde_reader::signature::TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Lprobe/Bound;".to_vec(),
    }];
    (record, attributes, parsed, candidate, erasures)
}

#[test]
fn void_generic_signature_stops_before_publishing_on_cancel_or_analysis_budget() {
    let (record, attributes, parsed, candidate, erasures) = generic_void_probe();
    let mut detached_record = record.clone();
    let projection =
        detached_record.take_generic_call_projection_state(GenericSignatureDisposition::Physical);
    assert!(detached_record.declaration.is_none());
    assert!(detached_record.text.is_empty());
    assert!(detached_record.markers.is_empty());
    let before = detached_record.clone();

    let mut success_budget = Budget::new(unlimited_annotation_test_limits());
    let declaration = generic_void_body_declaration(
        &detached_record,
        &projection,
        &attributes,
        &parsed,
        Some(&candidate),
        &erasures,
        b"probe/Setter",
        &[],
        &mut success_budget,
    )
    .expect("Java selects the generic void route")
    .expect("state-aware generic void proof reads the retained overlay");
    assert!(declaration.contains("<T extends probe.Bound> void set(T arg1, boolean arg2)"));

    let cancelled = jarde_reader::budget::CancellationToken::new();
    cancelled.cancel();
    let mut cancelled_budget =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancelled);
    let error = generic_void_body_declaration(
        &detached_record,
        &projection,
        &attributes,
        &parsed,
        Some(&candidate),
        &erasures,
        b"probe/Setter",
        &[],
        &mut cancelled_budget,
    )
    .expect("Java selects the generic void route")
    .expect_err("pre-cancellation stops the void Signature proof");
    assert!(matches!(error, Error::Cancelled { .. }));
    assert_eq!(detached_record, before);

    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 0;
    let mut exhausted = Budget::new(limits);
    let error = generic_void_body_declaration(
        &detached_record,
        &projection,
        &attributes,
        &parsed,
        Some(&candidate),
        &erasures,
        b"probe/Setter",
        &[],
        &mut exhausted,
    )
    .expect("Java selects the generic void route")
    .expect_err("an exhausted analysis budget stops the void Signature proof");
    assert!(matches!(error, Error::BudgetExceeded { .. }));
    assert_eq!(detached_record, before);
}

#[test]
fn declared_projection_replay_requires_exact_physical_body_and_recorded_metadata() {
    let (mut record, _, _) = array_return_projection_probe();
    let mut disposition = GenericSignatureDisposition::Physical;
    record
        .project_generic(
            &mut disposition,
            "public static java.util.Collection<?>[][] collectionGridDirect()".to_owned(),
            b"()[[Ljava/util/Collection<*>;",
            "same-run array-return proof",
            &mut Budget::new(unlimited_annotation_test_limits()),
        )
        .unwrap();
    let ClassSourceOutcome::Recovered { report, .. } = &record.outcome else {
        panic!("the real fixture retains its physical body");
    };
    assert!(!record.matches_current_text(&report.text));
    assert!(
        record
            .matches_declared_projection_input(
                disposition,
                None,
                &mut Budget::new(unlimited_annotation_test_limits())
            )
            .unwrap()
    );
    let marker_line = format!("        {}\n", record.markers[0]);
    assert!(record.text.contains(&marker_line));
    assert!(record.text.contains("        return "));
    for text in [
        record
            .text
            .replace("        return ", "        return null; // "),
        record.text.replace("// @method ", "// @method stale "),
        record.text.replace(&marker_line, ""),
        record.text.replace(
            &marker_line,
            &format!("{marker_line}        // unrecorded prior projection\n"),
        ),
    ] {
        assert_ne!(text, record.text);
        let mut changed = record.clone();
        changed.text = text;
        assert!(
            !changed
                .matches_declared_projection_input(
                    disposition,
                    None,
                    &mut Budget::new(unlimited_annotation_test_limits())
                )
                .unwrap(),
            "a stale generic flag does not authorize changed body or metadata: {}",
            changed.text
        );
    }
    let mut changed = record.clone();
    changed.markers[0].push_str(" stale recorded metadata");
    assert!(
        !changed
            .matches_declared_projection_input(
                disposition,
                None,
                &mut Budget::new(unlimited_annotation_test_limits())
            )
            .unwrap()
    );
    changed = record.clone();
    assert!(
        !changed
            .matches_declared_projection_input(
                GenericSignatureDisposition::Physical,
                None,
                &mut Budget::new(unlimited_annotation_test_limits())
            )
            .unwrap(),
        "unowned markers cannot opt another projection into the replay path"
    );
    let mut annotated = record.clone();
    annotated.annotations.uses.push("@Deprecated".into());
    annotated.text = prefix_method_annotations(annotated.text, &annotated.annotations);
    assert!(
        annotated
            .matches_declared_projection_input(
                disposition,
                None,
                &mut Budget::new(unlimited_annotation_test_limits())
            )
            .unwrap()
    );
    for text in [
        annotated.text.replace("    @Deprecated\n", ""),
        annotated.text.replace("@Deprecated", "@Override"),
        annotated
            .text
            .replace("    @Deprecated\n", "        @Deprecated\n"),
    ] {
        assert_ne!(text, annotated.text);
        let mut changed = annotated.clone();
        changed.text = text;
        assert!(
            !changed
                .matches_declared_projection_input(
                    disposition,
                    None,
                    &mut Budget::new(unlimited_annotation_test_limits())
                )
                .unwrap(),
            "recorded annotations must retain their exact spelling and placement"
        );
    }
    annotated.annotations.uses[0] = "@Override".into();
    assert!(
        !annotated
            .matches_declared_projection_input(
                disposition,
                None,
                &mut Budget::new(unlimited_annotation_test_limits())
            )
            .unwrap()
    );
}

#[test]
fn declared_projection_replay_propagates_budget_and_cancellation() {
    let (mut record, _, _) = array_return_projection_probe();
    let mut disposition = GenericSignatureDisposition::Physical;
    record
        .project_generic(
            &mut disposition,
            "public static java.util.Collection<?>[][] collectionGridDirect()".to_owned(),
            b"()[[Ljava/util/Collection<*>;",
            "same-run array-return proof",
            &mut Budget::new(unlimited_annotation_test_limits()),
        )
        .unwrap();
    assert_eq!(disposition, GenericSignatureDisposition::Projected);
    let before = record.clone();
    let mut measured = Budget::new(unlimited_annotation_test_limits());
    assert!(
        record
            .matches_declared_projection_input(disposition, None, &mut measured)
            .unwrap()
    );
    let exact_bytes = measured.usage().output_bytes;
    assert_eq!(exact_bytes, record.text.len() as u64);
    let mut exact = unlimited_annotation_test_limits();
    exact.output_bytes = exact_bytes;
    assert!(
        record
            .matches_declared_projection_input(disposition, None, &mut Budget::new(exact))
            .unwrap()
    );
    let mut short = unlimited_annotation_test_limits();
    short.output_bytes = exact_bytes - 1;
    assert!(matches!(
        record.matches_declared_projection_input(disposition, None, &mut Budget::new(short)),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::OutputBytes,
            ..
        })
    ));
    let (raw, _, _) = array_return_projection_probe();
    let mut cancelled_raw = Budget::new(unlimited_annotation_test_limits());
    cancelled_raw.cancellation_token().cancel();
    assert!(matches!(
        raw.matches_declared_projection_input(
            GenericSignatureDisposition::Physical,
            None,
            &mut cancelled_raw
        ),
        Err(Error::Cancelled { .. })
    ));
    let mut limits = unlimited_annotation_test_limits();
    limits.output_bytes = 0;
    assert!(matches!(
        record.matches_declared_projection_input(disposition, None, &mut Budget::new(limits)),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::OutputBytes,
            ..
        })
    ));
    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 0;
    assert!(matches!(
        record.matches_declared_projection_input(disposition, None, &mut Budget::new(limits)),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    let mut cancelled = Budget::new(unlimited_annotation_test_limits());
    cancelled.cancellation_token().cancel();
    assert!(matches!(
        record.matches_declared_projection_input(disposition, None, &mut cancelled),
        Err(Error::Cancelled { .. })
    ));
    assert_eq!(record, before);
}

#[test]
fn generic_call_projection_state_stops_atomically_and_clones_with_metering() {
    let (mut record, _, _, _, _) = generic_void_probe();
    record.no_body_kind = Some(NoBodyKind::Abstract);
    let old_marker = "// jarde: preexisting generic signature refusal".to_owned();
    record.markers.push(old_marker.clone());
    record.text = format!("    {old_marker}\n{}", record.text);

    let mut snapshot_budget = Budget::new(unlimited_annotation_test_limits());
    let mut state = record
        .generic_call_projection_state(GenericSignatureDisposition::Refused, &mut snapshot_budget)
        .expect("the pre-attempt projection state is retained");
    let mut raw_clone_budget = Budget::new(unlimited_annotation_test_limits());
    let before = state
        .clone_raw_for_stage(&mut raw_clone_budget)
        .expect("the raw state snapshot is metered");
    let before_record = record.clone();

    let signature = b"<T:Lprobe/Bound;>(TT;Z)V";
    let proof = "same-run AST/Code/SSA void-body proof";
    let marker = format!(
        "// jarde: generic Signature `{}` projected after descriptor erasure and {proof}",
        comment_text(&String::from_utf8_lossy(signature)),
    );
    let mut limits = unlimited_annotation_test_limits();
    limits.output_bytes = u64::try_from(marker.len()).unwrap_or(u64::MAX);
    let mut output_budget = Budget::new(limits);
    let error = state
        .project_generic(
            &record,
            "public <T extends probe.Bound> void set(T arg1, boolean arg2)".to_owned(),
            signature,
            proof,
            &mut output_budget,
        )
        .expect_err("rendered member bytes exceed the remaining output budget");
    assert!(matches!(error, Error::BudgetExceeded { .. }));
    assert_eq!(state, before);
    assert_eq!(record, before_record);

    let cancellation = crate::CancellationToken::new();
    cancellation.cancel();
    let mut cancelled =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancellation);
    let error = state
        .project_generic(
            &record,
            "public <T extends probe.Bound> void set(T arg1, boolean arg2)".to_owned(),
            signature,
            proof,
            &mut cancelled,
        )
        .expect_err("pre-cancellation stops before mutating the staged overlay");
    assert!(matches!(error, Error::Cancelled { .. }));
    assert_eq!(state, before);
    assert_eq!(record, before_record);

    let mut no_analysis_limits = unlimited_annotation_test_limits();
    no_analysis_limits.analysis_steps = 0;
    let mut no_analysis = Budget::new(no_analysis_limits);
    assert!(matches!(
        state.clone_raw_for_stage(&mut no_analysis),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    assert_eq!(state, before);
    assert_eq!(record, before_record);

    let mut no_output_limits = unlimited_annotation_test_limits();
    no_output_limits.output_bytes = 0;
    let mut no_output = Budget::new(no_output_limits);
    assert!(matches!(
        state.clone_raw_for_stage(&mut no_output),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::OutputBytes,
            ..
        })
    ));
    assert_eq!(state, before);
    assert_eq!(record, before_record);

    let mut metered_copy_budget = Budget::new(unlimited_annotation_test_limits());
    let copy = state
        .clone_raw_for_stage(&mut metered_copy_budget)
        .expect("a funded raw-state clone succeeds");
    assert_eq!(copy, state);
    assert_eq!(state, before);
    assert_eq!(record, before_record);
}

#[test]
fn void_generic_header_output_budget_publishes_no_partial_declaration() {
    let (mut record, _, _, _, _) = generic_void_probe();
    record.no_body_kind = Some(NoBodyKind::Abstract);
    let mut disposition = GenericSignatureDisposition::Physical;
    let before = record.clone();
    let mut limits = unlimited_annotation_test_limits();
    limits.output_bytes = 0;
    let error = record
        .project_generic(
            &mut disposition,
            "public <T extends probe.Bound> void set(T arg1, boolean arg2)".to_owned(),
            b"<T:Lprobe/Bound;>(TT;Z)V",
            "same-run AST/SSA void-body proof",
            &mut Budget::new(limits),
        )
        .expect_err("output budget rejects the complete staged projection");
    assert!(matches!(error, Error::BudgetExceeded { .. }));
    assert_eq!(record, before);
    assert!(!record.text.contains("<T extends"));
    assert_eq!(disposition, GenericSignatureDisposition::Physical);
}

#[test]
fn functional_withholding_uses_projected_state_not_markers_or_source_text() {
    let (mut failed, _, _, _, _) = generic_void_probe();
    let disposition = GenericSignatureDisposition::Physical;
    failed
        .markers
        .push("// jarde: generic Signature projected".to_owned());
    failed.text = "    public java.util.function.Function raw() { return value; }\n".to_owned();
    failed.withhold_unprojected_functional_body(disposition);
    assert!(failed.text.contains("typed functional source"));
    assert!(!failed.text.contains("Function raw"));

    let (mut projected, _, _, _, _) = generic_void_probe();
    let mut disposition = GenericSignatureDisposition::Physical;
    projected.no_body_kind = Some(NoBodyKind::Abstract);
    projected
        .project_generic(
            &mut disposition,
            "public <T extends probe.Bound> void set(T arg1, boolean arg2)".to_owned(),
            b"<T:Lprobe/Bound;>(TT;Z)V",
            "same-run AST/SSA void-body proof",
            &mut Budget::new(unlimited_annotation_test_limits()),
        )
        .expect("complete projection fits the budget");
    assert_eq!(disposition, GenericSignatureDisposition::Projected);
    let text = projected.text.clone();
    projected.withhold_unprojected_functional_body(disposition);
    assert_eq!(projected.text, text);
}

#[test]
fn anonymous_capture_class_facts_are_passed_as_typed_assembly_input() {
    const ANONYMOUS: &[u8] = include_bytes!(
        "../../../tests/fixtures/proved-java-structure/anonymous-capture/AnonymousCaptureCases$1.class"
    );
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let selected = jarde_reader::classfile::class_facts(ANONYMOUS, &mut budget)
        .expect("the committed Java 8 anonymous class is structurally readable");
    let shells: Vec<_> = selected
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
    let assembly = read_class_source_assembly_context(
        ANONYMOUS,
        &shells,
        &selected.constant_pool,
        &mut budget,
    )
    .expect("the selected class's nesting attributes decode into typed facts");

    assert!(assembly.inner_classes.iter().any(|inner| {
        jarde_reader::classfile::cp_class_name(&selected.constant_pool, inner.class_index)
            .is_ok_and(|name| name.0 == b"AnonymousCaptureCases$1")
            && inner.inner_name.is_none()
    }));
    let enclosing = assembly
        .enclosing_method
        .expect("anonymous local class has EnclosingMethod");
    assert_eq!(
        jarde_reader::classfile::cp_class_name(&selected.constant_pool, enclosing.class_index)
            .expect("enclosing class index resolves")
            .0,
        b"AnonymousCaptureCases"
    );
    let method = selected
        .constant_pool
        .iter()
        .find(|entry| entry.index == enclosing.method_index)
        .expect("enclosing method index resolves");
    let CpEntryKind::NameAndType {
        name, descriptor, ..
    } = &method.kind
    else {
        panic!("EnclosingMethod points to a NameAndType entry");
    };
    assert_eq!(name.0, b"baseArgumentAndCapture");
    assert_eq!(descriptor.0, b"()LAnonymousCaptureCases$Renderer;");
}

#[test]
fn ordinary_signature_types_spell_each_structured_argument_and_array() {
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let parsed = parse_method_signature(
        b"(Ljava/util/List<*>;Ljava/util/List<+Ljava/lang/Number;>;Ljava/util/List<-Ljava/lang/String;>;Ljava/util/Map<Ljava/lang/String;Ljava/util/List<Ljava/lang/Integer;>;>;[Ljava/util/List<Ljava/lang/String;>;)V",
        &mut budget,
    ).unwrap();
    let written = parsed
        .parameters
        .iter()
        .map(|ty| spell_ordinary_signature_type(ty, &[], &mut budget, 0).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        written,
        [
            "java.util.List<?>",
            "java.util.List<? extends java.lang.Number>",
            "java.util.List<? super java.lang.String>",
            "java.util.Map<java.lang.String, java.util.List<java.lang.Integer>>",
            "java.util.List<java.lang.String>[]",
        ]
    );
    let nested = parse_method_signature(b"(Lp/Outer.Inner;)V", &mut budget).unwrap();
    assert!(matches!(
        spell_ordinary_signature_type(&nested.parameters[0], &[], &mut budget, 0),
        Err(Error::Unsupported { .. })
    ));
}

#[test]
fn class_header_spelling_keeps_pool_names_the_member_spelling_refuses() {
    // The design premise this pin answers: the member/annotation spelling channel refuses
    // every `$`-named single-segment class, so the class header needs its own leaf rule —
    // the class file's own binary name (`class_name`), which is what the raw header already
    // states for every parent no `Signature` projects. Without the header rule the whole
    // parent MVP and the interface projection could not spell a single `$` name.
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let parsed = parse_method_signature(
        b"(LBR$Box<Ljava/lang/String;>;Ljava/lang/Comparable<LBR$Impl;>;Lp/Outer$Mid$Leaf<Ljava/lang/Integer;>;Ljava/lang/String;)V",
        &mut budget,
    )
    .unwrap();
    let written = parsed
        .parameters
        .iter()
        .map(|ty| spell_class_header_signature_type(ty, &[], &mut budget, 0).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        written,
        [
            "BR$Box<java.lang.String>",
            "java.lang.Comparable<BR$Impl>",
            "p.Outer$Mid$Leaf<java.lang.Integer>",
            "java.lang.String",
        ]
    );
    // The same types through the member spelling: the `$` names refuse (the boundary
    // `ordinary-parameterized-signatures` pinned), and the no-`$` name is byte-identical
    // between the two rules — the header rule changes nothing but the `$` refusal.
    assert_eq!(
        spell_ordinary_signature_type(&parsed.parameters[3], &[], &mut budget, 0).unwrap(),
        "java.lang.String"
    );
    for index in [0, 1, 2] {
        assert!(matches!(
            spell_ordinary_signature_type(&parsed.parameters[index], &[], &mut budget, 0),
            Err(Error::Unsupported { .. })
        ));
    }
    // A name that is not a Java identifier has no spelling under either rule.
    let bad = parse_method_signature(b"(Lp/Bad-Name;)V", &mut budget).unwrap();
    assert!(matches!(
        spell_class_header_signature_type(&bad.parameters[0], &[], &mut budget, 0),
        Err(Error::Unsupported { .. })
    ));
}

#[test]
fn selected_member_path_spells_only_exact_nested_signature_segments() {
    let identity = jarde_reader::model::PhysicalDefinitionId {
        location: jarde_reader::model::PhysicalClassLocation::StandaloneRoot {
            snapshot: jarde_reader::model::SnapshotId("member-path-test".to_owned()),
        },
        class_bytes: jarde_reader::model::ClassBytesId {
            digest: jarde_reader::model::Digest("member-path".to_owned()),
            length: 0,
        },
        variant: jarde_reader::model::PhysicalVariant::Base,
    };
    let path = vec![
        jarde_java::report::MemberInnerSourceSegmentInput {
            definition: identity.clone(),
            binary_name: jarde_reader::model::JvmBytes::from_unicode("matrix/Outer"),
            source_name: "matrix.Outer".to_owned(),
            type_parameter_count: 0,
            enclosing_binary_name: None,
            is_static: true,
        },
        jarde_java::report::MemberInnerSourceSegmentInput {
            definition: identity.clone(),
            binary_name: jarde_reader::model::JvmBytes::from_unicode("matrix/Outer$A"),
            source_name: "matrix.Outer.A".to_owned(),
            type_parameter_count: 1,
            enclosing_binary_name: Some(jarde_reader::model::JvmBytes::from_unicode(
                "matrix/Outer",
            )),
            is_static: true,
        },
        jarde_java::report::MemberInnerSourceSegmentInput {
            definition: identity,
            binary_name: jarde_reader::model::JvmBytes::from_unicode("matrix/Outer$A$Generic"),
            source_name: "matrix.Outer.A.Generic".to_owned(),
            type_parameter_count: 1,
            enclosing_binary_name: Some(jarde_reader::model::JvmBytes::from_unicode(
                "matrix/Outer$A",
            )),
            is_static: false,
        },
    ];
    let mut budget = Budget::new(unlimited_annotation_test_limits());

    let raw = parse_method_signature(b"(Lmatrix/Outer$A;)Lmatrix/Outer$A;", &mut budget).unwrap();
    assert_eq!(
        spell_ordinary_signature_type_with_member_path(
            &raw.parameters[0],
            &[],
            &path,
            &mut budget,
            0,
        )
        .unwrap(),
        "matrix.Outer.A"
    );

    let parameterized = parse_method_signature(
        b"(Lmatrix/Outer$A<Ljava/lang/String;>;)Lmatrix/Outer$A<Ljava/lang/String;>.Generic<Ljava/lang/Integer;>;",
        &mut budget,
    )
    .unwrap();
    assert_eq!(
        spell_ordinary_signature_type_with_member_path(
            &parameterized.parameters[0],
            &[],
            &path,
            &mut budget,
            0,
        )
        .unwrap(),
        "matrix.Outer.A<java.lang.String>"
    );
    assert_eq!(
        spell_ordinary_signature_type_with_member_path(
            parameterized.result.as_ref().unwrap(),
            &[],
            &path,
            &mut budget,
            0,
        )
        .unwrap(),
        "matrix.Outer.A<java.lang.String>.Generic<java.lang.Integer>"
    );

    let wrong_arity = parse_method_signature(
        b"(Lmatrix/Outer$A<Ljava/lang/String;Ljava/lang/Integer;>;)V",
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        spell_ordinary_signature_type_with_member_path(
            &wrong_arity.parameters[0],
            &[],
            &path,
            &mut budget,
            0,
        ),
        Err(Error::Unsupported { .. })
    ));

    let omitted_enclosing = parse_method_signature(
        b"(Lmatrix/Outer$A$Generic<Ljava/lang/Integer;>;)V",
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        spell_ordinary_signature_type_with_member_path(
            &omitted_enclosing.parameters[0],
            &[],
            &path,
            &mut budget,
            0,
        ),
        Err(Error::Unsupported { .. })
    ));

    let legal_dollar_name =
        parse_method_signature(b"(Lmatrix/Dollar$Type;)V", &mut budget).unwrap();
    assert!(matches!(
        spell_ordinary_signature_type_with_member_path(
            &legal_dollar_name.parameters[0],
            &[],
            &path,
            &mut budget,
            0,
        ),
        Err(Error::Unsupported { .. })
    ));
}

/// The shape [`jarde_java::recover`] emits, so the split is tested against the text it really
/// produces rather than against a convenient one.
const ARTIFACT: &str = "// @method run()V\n// @declaration an instance method of `p/T`\n\
                        // recovered from bytecode; presentation is not claimed to compile\n\
                        {\n    if (arg0) {\n        return;\n    }\n}\n";

#[test]
fn one_field_descriptor_is_spelled_as_java_spells_it() {
    for (descriptor, expected) in [
        (&b"I"[..], "int"),
        (b"Z", "boolean"),
        (b"J", "long"),
        (b"Ljava/lang/String;", "java.lang.String"),
        (b"[I", "int[]"),
        (b"[[J", "long[][]"),
        (b"[Ljava/util/List;", "java.util.List[]"),
    ] {
        assert_eq!(
            field_type(descriptor).as_deref(),
            Some(expected),
            "descriptor {}",
            String::from_utf8_lossy(descriptor)
        );
    }
}

#[test]
fn bytes_that_are_not_a_field_descriptor_are_refused_rather_than_guessed() {
    for descriptor in [
        &b""[..],
        b"V",
        b"II",
        b"Il",
        b"Ljava/lang/String",
        b"[Z]",
        b"L;",
        b"(",
        b"not-a-descriptor",
    ] {
        assert_eq!(
            field_type(descriptor),
            None,
            "descriptor {}",
            String::from_utf8_lossy(descriptor)
        );
    }
}

/// P3 6.7: the third argument is the member's own `ACC_VARARGS`, and none of the descriptors
/// below declares one — the flag is stated by the test after this one, because it is the only
/// part of the reading it changes.
#[test]
fn one_method_descriptor_is_spelled_with_its_slots_and_its_return_type() {
    let signature =
        method_descriptor(b"(JLjava/lang/String;[I)V", true, false).expect("a method descriptor");
    assert_eq!(
        signature.parameters,
        vec![
            ("long".to_owned(), 0),
            ("java.lang.String".to_owned(), 2),
            ("int[]".to_owned(), 3),
        ],
        "a wide parameter occupies two slots, and the next one starts after it"
    );
    assert!(!signature.varargs, "no `ACC_VARARGS` is set on this member");
    assert_eq!(signature.returns, None, "`V` states no return type");
    assert_eq!(signature.slots, 4);

    let empty =
        method_descriptor(b"()[Ljava/lang/Object;", true, false).expect("a method descriptor");
    assert!(empty.parameters.is_empty());
    assert!(
        !empty.varargs,
        "there is no parameter for the flag to reach"
    );
    assert_eq!(empty.returns.as_deref(), Some("java.lang.Object[]"));
    assert_eq!(empty.slots, 0);
}

#[test]
fn method_parameters_need_a_complete_safe_slot_projection() {
    let entry = |name: Option<&[u8]>, flags| jarde_reader::classfile::MethodParameterFacts {
        name_index: u16::from(name.is_some()),
        name: name.map(|name| jarde_reader::model::JvmBytes(name.to_vec())),
        access_flags: flags,
    };
    let entries = [entry(Some(b"first"), 0), entry(Some(b"second"), ACC_FINAL)];
    let proved = prove_method_parameters(&entries, b"(JDI)V", 0);
    assert!(proved.is_none(), "descriptor count must match");
    let proved = prove_method_parameters(&entries, b"(JD)V", 0).unwrap();
    assert_eq!(
        proved.iter().map(|item| item.slot).collect::<Vec<_>>(),
        [1, 3]
    );
    assert!(proved[1].is_final);
    let static_proved = prove_method_parameters(&entries, b"(JD)V", ACC_STATIC).unwrap();
    assert_eq!(
        static_proved
            .iter()
            .map(|item| item.slot)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    for entries in [
        [entry(None, 0), entry(Some(b"second"), 0)],
        [entry(Some(b"first"), 0x1000), entry(Some(b"second"), 0)],
        [entry(Some(b"first"), 0x8000), entry(Some(b"second"), 0)],
    ] {
        assert!(prove_method_parameters(&entries, b"(JD)V", 0).is_none());
    }
    assert!(prove_method_parameters(&entries, b"(JD)V", 0x0040).is_none());
    assert!(
        prove_method_parameters(
            &[entry(Some(b"wide"), 0), entry(Some(b"arg2"), 0)],
            b"(JLjava/lang/String;)V",
            0,
        )
        .is_some(),
        "source spelling resolves a wide-slot fallback collision after slot proof"
    );
}

#[test]
fn method_parameter_names_preserve_raw_metadata_and_share_body_spelling() {
    let names = [
        JvmBytes::from_unicode("𐐀"),
        JvmBytes(vec![0xed, 0xa0, 0x81]),
        JvmBytes::from_unicode("class"),
        JvmBytes::from_unicode("class"),
    ];
    let entries = names
        .iter()
        .map(|name| jarde_reader::classfile::MethodParameterFacts {
            name_index: 1,
            name: Some(name.clone()),
            access_flags: 0,
        })
        .collect::<Vec<_>>();
    let proved = prove_method_parameters(&entries, b"(IIII)V", ACC_STATIC).unwrap();
    assert_eq!(
        proved
            .iter()
            .map(|parameter| &parameter.name)
            .collect::<Vec<_>>(),
        names.iter().collect::<Vec<_>>()
    );
    let evidence = proved
        .iter()
        .map(|parameter| SlotEvidence::Whole(parameter.name.clone()))
        .collect::<Vec<_>>();
    let table = NameTable::build(4, 4, &evidence);
    assert_eq!(table.whole(0).unwrap().text(), "𐐀");
    assert!(table.whole(1).unwrap().aliased().is_some());
    assert_ne!(
        table.whole(2).unwrap().text(),
        table.whole(3).unwrap().text()
    );
    for raw in [vec![0], vec![0xf0, 0x90, 0x90, 0x80], vec![0xed, 0xa0]] {
        let entries = [jarde_reader::classfile::MethodParameterFacts {
            name_index: 1,
            name: Some(JvmBytes(raw)),
            access_flags: 0,
        }];
        assert!(prove_method_parameters(&entries, b"(I)V", ACC_STATIC).is_none());
    }
}

#[test]
fn wildcard_array_return_projection_requires_the_same_reifiable_array_shape() {
    let physical = "java.util.Collection[][]";
    for (signature, physical, expected) in [
        (
            b"()[[Ljava/util/Collection<*>;".as_slice(),
            "java.util.Collection[][]",
            true,
        ),
        (
            b"()[Ljava/util/Map<**>;".as_slice(),
            "java.util.Map[]",
            true,
        ),
        (
            b"()[[Ljava/util/Collection<Ljava/lang/String;>;".as_slice(),
            "java.util.Collection[][]",
            false,
        ),
        (
            b"()[[Ljava/util/Collection<+Ljava/lang/Number;>;".as_slice(),
            "java.util.Collection[][]",
            false,
        ),
        (
            b"()[[Ljava/util/Collection<-Ljava/lang/String;>;".as_slice(),
            "java.util.Collection[][]",
            false,
        ),
        (b"()TT;".as_slice(), "java.util.Collection[][]", false),
        (
            b"()[Ljava/util/Collection<*>;".as_slice(),
            "java.util.Collection[][]",
            false,
        ),
        (
            b"()[[Ljava/util/List<*>;".as_slice(),
            "java.util.Collection[][]",
            false,
        ),
        (b"()V".as_slice(), "java.util.Collection[][]", false),
    ] {
        let mut budget = Budget::new(unlimited_annotation_test_limits());
        let parsed = parse_method_signature(signature, &mut budget).unwrap();
        assert_eq!(
            wildcard_array_return_matches(
                physical,
                parsed.result.as_ref(),
                Some(physical),
                &mut budget,
            )
            .unwrap(),
            expected,
            "Signature shape {signature:?}"
        );
    }
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let parsed = parse_method_signature(b"()[[Ljava/util/Collection<*>;", &mut budget).unwrap();
    assert!(
        !wildcard_array_return_matches(
            "java.util.Collection[]",
            parsed.result.as_ref(),
            Some(physical),
            &mut budget,
        )
        .unwrap(),
        "the same-run array spelling must equal the physical descriptor spelling"
    );
}

#[test]
fn ordinary_parameterized_declaration_requires_array_candidate_and_unbounded_wildcards() {
    let (record, attributes, candidate) = array_return_projection_probe();
    let physical_descriptor = record.item.descriptor.raw().0.as_slice();
    for (signature, erasure_matches, accepted) in [
        (b"()[[Ljava/util/Collection<*>;".as_slice(), true, true),
        (
            b"()[[Ljava/util/Collection<Ljava/lang/Object;>;".as_slice(),
            true,
            false,
        ),
        (
            b"()[[Ljava/util/Collection<+Ljava/lang/Object;>;".as_slice(),
            true,
            false,
        ),
        (
            b"()[[Ljava/util/Collection<-Ljava/lang/Object;>;".as_slice(),
            true,
            false,
        ),
        (b"<T:Ljava/util/Collection;>()[[TT;".as_slice(), true, false),
        (b"()[Ljava/util/Collection<*>;".as_slice(), false, false),
        (b"()[[Ljava/util/List<*>;".as_slice(), false, false),
    ] {
        let mut budget = Budget::new(unlimited_annotation_test_limits());
        let parsed = parse_method_signature(signature, &mut budget).unwrap();
        if erasure_matches {
            prove_method_signature_erasure_with_class_scope(
                &parsed,
                physical_descriptor,
                &[],
                &[],
                &mut budget,
            )
            .expect("same-erasure Signature control is reader-valid");
        }
        let projected = ordinary_parameterized_declaration(
            &record,
            None,
            &attributes,
            &parsed,
            Some(&candidate),
            0x0021,
            b"Main",
            Some(b"java/lang/Object"),
            &[],
            &[],
            &mut budget,
        );
        if accepted {
            assert_eq!(
                projected.unwrap().0,
                "public static java.util.Collection<?>[][] collectionGridDirect()"
            );
        } else {
            assert!(
                projected.is_err(),
                "ordinary declaration path accepted Signature {signature:?}"
            );
        }
    }

    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let parsed = parse_method_signature(b"()[[Ljava/util/Collection<*>;", &mut budget).unwrap();
    let missing = ordinary_parameterized_declaration(
        &record,
        None,
        &attributes,
        &parsed,
        None,
        0x0021,
        b"Main",
        Some(b"java/lang/Object"),
        &[],
        &[],
        &mut budget,
    );
    assert!(
        missing.is_err(),
        "the real declaration path requires its same-run candidate"
    );
}

#[test]
fn wildcard_array_declaration_gate_propagates_budget_and_cancellation() {
    let parsed = parse_method_signature(
        b"()[[Ljava/util/Collection<*>;",
        &mut Budget::new(unlimited_annotation_test_limits()),
    )
    .unwrap();
    let cancelled = jarde_reader::budget::CancellationToken::new();
    cancelled.cancel();
    let mut cancelled_budget =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancelled);
    assert!(matches!(
        wildcard_array_return_matches(
            "java.util.Collection[][]",
            parsed.result.as_ref(),
            Some("java.util.Collection[][]"),
            &mut cancelled_budget,
        ),
        Err(Error::Cancelled { .. })
    ));

    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 0;
    let mut exhausted = Budget::new(limits);
    assert!(matches!(
        wildcard_array_return_matches(
            "java.util.Collection[][]",
            parsed.result.as_ref(),
            Some("java.util.Collection[][]"),
            &mut exhausted,
        ),
        Err(Error::BudgetExceeded { .. })
    ));

    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 5;
    let mut exhausted_during_arguments = Budget::new(limits);
    assert!(matches!(
        wildcard_array_return_matches(
            "java.util.Collection[][]",
            parsed.result.as_ref(),
            Some("java.util.Collection[][]"),
            &mut exhausted_during_arguments,
        ),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AnalysisSteps,
            ..
        })
    ));
}

#[test]
fn projected_parameter_names_and_final_are_one_declaration() {
    let signature =
        method_descriptor(b"(Ljava/lang/String;I)Ljava/lang/String;", false, false).unwrap();
    let parameters = vec![
        ProvedMethodParameter {
            slot: 1,
            name: JvmBytes::from_unicode("paramStr"),
            is_final: false,
        },
        ProvedMethodParameter {
            slot: 2,
            name: JvmBytes::from_unicode("number"),
            is_final: true,
        },
    ];
    let facts = RecoveryFacts::new(
        jarde_java::MethodFacts::new("named", "(Ljava/lang/String;I)Ljava/lang/String;", 3)
            .with_access_flags(0),
    )
    .with_debug_locals(vec![
        jarde_java::DebugLocal::named(1, "paramStr"),
        jarde_java::DebugLocal::named(2, "number"),
    ]);
    assert_eq!(
        arguments(
            Some(&facts),
            None,
            &signature,
            SourceClassNames::default(),
            &[],
            &[],
            Some(&parameters)
        ),
        "(java.lang.String paramStr, final int number)"
    );
    assert_eq!(
        arguments(
            None,
            None,
            &signature,
            SourceClassNames::default(),
            &[],
            &[],
            Some(&parameters)
        ),
        "(java.lang.String arg1, int arg2)"
    );
    let lvt = facts.clone().with_debug_locals(vec![
        jarde_java::DebugLocal::over(1, "paramStr", 0, 4),
        jarde_java::DebugLocal::over(2, "number", 0, 4),
    ]);
    assert_eq!(
        arguments(
            Some(&lvt),
            None,
            &signature,
            SourceClassNames::default(),
            &[],
            &[],
            Some(&parameters)
        ),
        "(java.lang.String paramStr, int number)"
    );
}

/// P3 6.7: `ACC_VARARGS` (0x0080) is the member's own fact that its **last** parameter is the
/// variable-arity one, and the two facts it takes to write a `...` meet in the signature: the
/// flag, and a descriptor whose last component is an array. The reading of the descriptor itself
/// does not move — the types stay the arrays the bytes state — and the dots are what the
/// parameter list writes for the one position the flag reaches.
#[test]
fn a_varargs_flag_writes_the_last_parameters_array_as_the_dots() {
    let ints = method_descriptor(b"(I[I)V", true, true).expect("a method descriptor");
    assert_eq!(
        ints.parameters,
        vec![("int".to_owned(), 0), ("int[]".to_owned(), 1)],
        "the descriptor's own types are read the same way with and without the flag"
    );
    assert!(ints.varargs);
    assert_eq!(
        arguments(
            None,
            None,
            &ints,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "(int arg0, int... arg1)"
    );

    // `[[B`: the dots take the place of the **last** `[]`, so the element type keeps the `[]`
    // it has and the parameter is written `byte[]...`, never `byte[][]` or `byte...`.
    let grid = method_descriptor(b"([[B)V", true, true).expect("a method descriptor");
    assert_eq!(
        arguments(
            None,
            None,
            &grid,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "(byte[]... arg0)"
    );

    // The controls. The same descriptor without the flag keeps the array spelling, and the flag
    // on a member whose last parameter is not an array is written as the descriptor states it.
    let without_the_flag = method_descriptor(b"(I[I)V", true, false).expect("a method descriptor");
    assert!(!without_the_flag.varargs);
    assert_eq!(
        arguments(
            None,
            None,
            &without_the_flag,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "(int arg0, int[] arg1)"
    );
    let not_an_array = method_descriptor(b"(II)V", true, true).expect("a method descriptor");
    assert!(!not_an_array.varargs, "no `...` is invented for an `int`");
    assert_eq!(
        arguments(
            None,
            None,
            &not_an_array,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "(int arg0, int arg1)"
    );
    let no_parameters = method_descriptor(b"()V", true, true).expect("a method descriptor");
    assert!(
        !no_parameters.varargs,
        "there is no last parameter to reach"
    );
    assert_eq!(
        arguments(
            None,
            None,
            &no_parameters,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "()"
    );

    // The flag reaches the descriptor's last parameter and not the slot the receiver holds: an
    // instance member's `this` is no position of the list, so the dots land on slot 1 here.
    let instance = method_descriptor(b"([I)V", false, true).expect("a method descriptor");
    assert_eq!(
        arguments(
            None,
            None,
            &instance,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "(int... arg1)"
    );
}

#[test]
fn recovered_names_follow_parameter_slots_across_a_wide_value() {
    let signature = method_descriptor(b"(JI)I", true, false).expect("a method descriptor");
    let recovered = [Some("arg0_2".to_owned()), None, Some("arg2_2".to_owned())];
    assert_eq!(
        arguments(
            None,
            Some(&recovered),
            &signature,
            SourceClassNames::default(),
            &[],
            &[],
            None
        ),
        "(long arg0_2, int arg2_2)"
    );
}

/// JVMS 2.6.1: an array fills **one** slot whatever its element type, and a member that is not
/// `static` puts its receiver in slot 0 — the two facts the parameter names of a declaration are
/// looked up by, and the two the body's own `arg<slot>` names are numbered by.
#[test]
fn an_arrays_element_width_does_not_move_the_parameters_after_it() {
    let static_mixed = method_descriptor(b"([JI)V", true, false).expect("a method descriptor");
    assert_eq!(
        static_mixed.parameters,
        vec![("long[]".to_owned(), 0), ("int".to_owned(), 1)],
        "`long[]` is a reference: the `int` after it is at slot 1, not at slot 2"
    );
    assert_eq!(static_mixed.slots, 2);

    let instance_mixed = method_descriptor(b"([JI)V", false, false).expect("a method descriptor");
    assert_eq!(
        instance_mixed.parameters,
        vec![("long[]".to_owned(), 1), ("int".to_owned(), 2)],
        "slot 0 holds the receiver of a member that is not static"
    );
    assert_eq!(instance_mixed.slots, 3);

    let double_grid = method_descriptor(b"([[DJ)J", true, false).expect("a method descriptor");
    assert_eq!(
        double_grid.parameters,
        vec![("double[][]".to_owned(), 0), ("long".to_owned(), 1)],
        "a two-dimensional `double[][]` is one slot, and the `long` after it two"
    );
    assert_eq!(double_grid.slots, 3);

    // The controls: a `double` written on its own really is two slots, and an `int[]` (whose
    // element is one slot wide) reads the same way before and after this rule.
    let wide = method_descriptor(b"(DI)J", true, false).expect("a method descriptor");
    assert_eq!(
        wide.parameters,
        vec![("double".to_owned(), 0), ("int".to_owned(), 2)]
    );
    assert_eq!(wide.slots, 3);
    assert_eq!(wide.returns.as_deref(), Some("long"));
    let narrow_array = method_descriptor(b"([II)V", true, false).expect("a method descriptor");
    assert_eq!(
        narrow_array.parameters,
        vec![("int[]".to_owned(), 0), ("int".to_owned(), 1)]
    );
}

#[test]
fn bytes_that_are_not_a_method_descriptor_are_refused_rather_than_guessed() {
    for descriptor in [
        &b""[..],
        b"I",
        b"()",
        b"()VV",
        b"(I",
        b"(I)Z ",
        b"not-a-descriptor",
        // An object name Java cannot write is no type: a type position states a Java type or
        // states that it could not be written, and a lossy spelling is neither.
        b"(L\xff;)V",
    ] {
        assert_eq!(
            // P3 6.7: the varargs flag is stated **beside** the descriptor the parameter list is
            // read from, so a descriptor that is not one is refused before a flag can matter.
            method_descriptor(descriptor, true, false),
            None,
            "descriptor {}",
            String::from_utf8_lossy(descriptor)
        );
        assert!(!spellable_descriptor(descriptor));
    }
    assert!(spellable_descriptor(b"()V"));
    assert!(spellable_descriptor(b"(JLjava/lang/String;[I)V"));
    assert!(spellable_descriptor(b"([JI)V"));
}

#[test]
fn one_internal_name_is_spelled_dotted_and_nothing_else_about_it_changes() {
    assert_eq!(
        class_name(b"p/Outer$Inner"),
        Some("p.Outer$Inner".to_owned())
    );
    assert_eq!(
        class_name(b"HistoricalControlFlow"),
        Some("HistoricalControlFlow".to_owned())
    );
    assert_eq!(class_name(b"a/b/C"), Some("a.b.C".to_owned()));
}

#[test]
fn a_binary_name_is_split_where_its_own_last_slash_is() {
    // The class's own name: the package is everything before the **last** `/`, and a `$` inside
    // either part stays where it is — no nesting relation is read out of it.
    assert_eq!(simple_name(b"a/b/C"), Some("C".to_owned()));
    assert_eq!(
        simple_name(b"p/Outer$Inner"),
        Some("Outer$Inner".to_owned())
    );
    assert_eq!(simple_name(b"p/More17$1"), Some("More17$1".to_owned()));
    assert_eq!(simple_name(b"C"), Some("C".to_owned()));
    assert_eq!(simple_name(b"p/_"), Some("_".to_owned()));
    for raw in [
        b"p/a-b".as_slice(),
        b"p/class",
        b"p/9Box",
        b"p/package-info",
    ] {
        assert_eq!(simple_name(raw), None);
    }

    // The package line the same split states; a name with no `/` is the default package, which
    // writes no line at all.
    assert_eq!(package_name(b"a/b/C"), Some("a.b".to_owned()));
    assert_eq!(package_name(b"p/Outer$Inner"), Some("p".to_owned()));
    assert_eq!(package_name(b"C"), None);
}

#[test]
fn raw_class_names_decode_mutf8_without_using_display_identity() {
    let raw = JvmBytes::from_unicode("𐐀pkg/𐐁Outer$𐐂Inner");
    assert_eq!(class_name(&raw.0), Some("𐐀pkg.𐐁Outer$𐐂Inner".to_owned()));
    assert_eq!(simple_name(&raw.0), Some("𐐁Outer$𐐂Inner".to_owned()));
    assert_eq!(package_name(&raw.0), Some("𐐀pkg".to_owned()));
    assert!(legal_package_name(&JvmBytes::from_unicode("𐐀pkg/𐐁part").0));
    assert_eq!(class_name(b"p/\xed\xa0\x81"), None);
    assert_eq!(simple_name(b"p/\xed\xa0\x81"), None);
    assert_eq!(class_name(b"p/\xf0\x90\x90\x80"), None);
    assert_eq!(class_name(&JvmBytes::from_unicode("p/\u{fffd}").0), None);
    assert!(!legal_package_name(b"p/\xed\xa0\x81"));
    assert!(!legal_package_name(b"p/bad-name"));
}

#[test]
fn raw_field_supplementary_declaration_keeps_its_scalar_spelling() {
    let name = JvmBytes::from_unicode("𐐀count");
    assert_eq!(written_name(&name.0), ("𐐀count".to_owned(), false));
}

#[test]
fn a_name_java_cannot_spell_becomes_the_deterministic_alias() {
    assert_eq!(written_name(b"run"), ("run".to_owned(), false));
    assert_eq!(written_name(b"int"), ("int_".to_owned(), true));
    assert_eq!(written_name(b"weird-name"), ("weird_name".to_owned(), true));
    assert_eq!(
        written_name(b"weird-name"),
        written_name(b"weird-name"),
        "the alias is a function of the raw name alone"
    );
}

#[test]
fn shared_member_writer_lengths_preserve_unicode_blank_lines_and_annotations() {
    let declaration = "public void 𐐀雪()";
    let marker_sets = [
        vec![],
        vec![String::new()],
        vec!["// 𐐀 marker".to_owned()],
        vec!["// first\n\n// 雪\n".to_owned()],
    ];
    let envelopes = ["", "// @method 𐐀雪()V\n", "\n// 注\n\n"];
    let bodies = ["", "    return;\n", "    String value = \"𐐀雪\";\n\n"];
    let annotation_sets = [vec![], vec!["@p.𐐀A".to_owned(), "@p.注".to_owned()]];
    let mut checked = 0;
    for markers in &marker_sets {
        for envelope in envelopes {
            for body in bodies {
                for annotations in &annotation_sets {
                    let uses = MemberAnnotationUses {
                        uses: annotations.clone(),
                        ..Default::default()
                    };
                    let block = prefix_method_annotations(
                        block_member(
                            declaration,
                            Placed::Block(Artifact {
                                envelope,
                                statements: body,
                            }),
                            markers,
                        ),
                        &uses,
                    );
                    assert_eq!(
                        block_member_text_bytes(declaration, envelope, body, markers, &uses),
                        u64::try_from(block.len()).unwrap(),
                        "UTF-8 bytes and blank-line indentation must match real rendering"
                    );
                    let no_body =
                        prefix_method_annotations(declaration_member(declaration, markers), &uses);
                    assert_eq!(
                        declaration_member_text_bytes(declaration, markers, &uses),
                        u64::try_from(no_body.len()).unwrap()
                    );
                    if !annotations.is_empty() {
                        assert!(block.starts_with("    @p.𐐀A\n    @p.注\n"));
                        assert!(no_body.starts_with("    @p.𐐀A\n    @p.注\n"));
                    }
                    assert!(block.ends_with("    }\n"));
                    assert!(no_body.ends_with("public void 𐐀雪();\n"));
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 72);
    println!("BU_WRITER_LENGTH pairs={checked}");
}

#[test]
fn one_artifact_is_split_at_its_own_block() {
    let artifact = artifact(ARTIFACT).expect("the emitter's own shape");
    assert_eq!(
        artifact.envelope,
        "// @method run()V\n// @declaration an instance method of `p/T`\n\
         // recovered from bytecode; presentation is not claimed to compile\n"
    );
    assert_eq!(
        artifact.statements, "    if (arg0) {\n        return;\n    }\n",
        "the statements keep the one level of indentation their own block gave them"
    );
}

#[test]
fn a_text_that_is_not_that_shape_is_not_placed() {
    assert!(artifact("").is_none());
    assert!(artifact("// only comments\n").is_none());
    assert!(artifact("{\n    return;\n}\ntrailing\n").is_none());
    assert!(artifact("}\n{\n").is_none());
    assert!(
        artifact("{\n    return;\n}\n").is_some(),
        "an empty envelope is still the shape"
    );
}

#[test]
fn one_member_block_puts_the_envelope_and_the_statements_at_the_same_depth() {
    let artifact = artifact(ARTIFACT).expect("the emitter's own shape");
    let member = block_member(
        "public void run()",
        Placed::Block(artifact),
        &["// jarde: a marker".to_owned()],
    );
    assert_eq!(
        member,
        "    public void run() {\n\
         \x20       // jarde: a marker\n\
         \x20       // @method run()V\n\
         \x20       // @declaration an instance method of `p/T`\n\
         \x20       // recovered from bytecode; presentation is not claimed to compile\n\
         \x20       if (arg0) {\n\
         \x20           return;\n\
         \x20       }\n\
         \x20   }\n"
    );
}

#[test]
fn one_member_without_an_artifact_keeps_its_marker_inside_the_block() {
    let member = block_member(
        "public void run()",
        Placed::Without,
        &["// jarde: no body".to_owned()],
    );
    assert_eq!(
        member,
        "    public void run() {\n        // jarde: no body\n    }\n"
    );
}

#[test]
fn one_member_whose_artifact_cannot_be_placed_quotes_it_line_by_line() {
    let member = block_member(
        "public void run()",
        Placed::Quoted("not a block\n"),
        &["// jarde: not placed".to_owned()],
    );
    assert_eq!(
        member,
        "    public void run() {\n        // jarde: not placed\n        // not a block\n    }\n"
    );
}

#[test]
fn one_stop_code_is_the_engines_own_spelling_of_its_reason() {
    let cancelled = ExecutionReport::Cancelled {
        usage: UsageSnapshot::default(),
    };
    assert_eq!(stop_code(&cancelled).as_deref(), Some("cancelled"));
    let budget = ExecutionReport::Partial {
        reason: TerminationReason::BudgetExceeded {
            dimension: crate::BudgetDimension::MethodBodies,
        },
        usage: UsageSnapshot::default(),
    };
    assert_eq!(
        stop_code(&budget).as_deref(),
        Some("budget_exceeded_method_bodies")
    );
    let complete = ExecutionReport::Complete {
        usage: UsageSnapshot::default(),
    };
    assert_eq!(stop_code(&complete), None);
}

#[test]
fn member_annotation_budget_stop_keeps_the_raw_shell_unread() {
    let mut discovery = Budget::new(unlimited_annotation_test_limits());
    let class = jarde_reader::classfile::class_facts(MEMBER_ANNOTATION_TARGET, &mut discovery)
        .expect("the frozen class structure");
    let field = class
        .fields
        .iter()
        .find(|field| field.name.raw().0 == b"field")
        .expect("the annotated field");
    let mut limits = unlimited_annotation_test_limits();
    limits.attribute_bytes = 0;
    let mut budget = Budget::new(limits);

    let read = declared_member_annotations(
        MEMBER_ANNOTATION_TARGET,
        field,
        &class.constant_pool,
        &mut budget,
    );

    assert_eq!(read.facts.declaration.attributes.len(), 1);
    assert_eq!(
        read.facts.declaration.attributes[0].attribute.name.raw().0,
        b"RuntimeVisibleAnnotations"
    );
    assert!(read.facts.declaration.attributes[0].annotations.is_empty());
    assert!(read.facts.declaration.refusals[0].contains("budget exceeded for AttributeBytes"));
    assert!(matches!(
        read.errors.as_slice(),
        [Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AttributeBytes,
            ..
        }]
    ));
}

#[test]
fn member_annotation_cancellation_keeps_the_raw_shell_unread() {
    let mut discovery = Budget::new(unlimited_annotation_test_limits());
    let class = jarde_reader::classfile::class_facts(MEMBER_ANNOTATION_TARGET, &mut discovery)
        .expect("the frozen class structure");
    let field = class
        .fields
        .iter()
        .find(|field| field.name.raw().0 == b"field")
        .expect("the annotated field");
    let cancellation = crate::CancellationToken::new();
    cancellation.cancel();
    let mut budget =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancellation);

    let read = declared_member_annotations(
        MEMBER_ANNOTATION_TARGET,
        field,
        &class.constant_pool,
        &mut budget,
    );

    assert_eq!(read.facts.declaration.attributes.len(), 1);
    assert!(read.facts.declaration.attributes[0].annotations.is_empty());
    assert!(read.facts.declaration.refusals[0].contains("cancelled:"));
    assert!(matches!(read.errors.as_slice(), [Error::Cancelled { .. }]));
}

#[test]
fn field_write_parameter_proof_distinguishes_published_generic_and_raw_parameters() {
    use jarde_reader::signature::{ClassType, ClassTypeSegment, SignatureType, TypeArgument};

    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let field = parse_field_signature(b"Ljava/util/List<TT;>;", &mut budget)
        .expect("the target List<T> signature parses")
        .ty;
    let published = parse_method_signature(b"(Ljava/util/List<Ljava/lang/String;>;)V", &mut budget)
        .expect("the published List<String> parameter parses");
    let raw_descriptor = b"Ljava/util/List;".to_vec();
    let method_identity = generic_void_probe().0.item.identity;
    let source = SameClassFieldWriteSource::Parameter {
        method: method_identity.clone(),
        slot: 1,
    };
    let class_scope = vec![jarde_reader::signature::TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Object;".to_vec(),
    }];
    let string_literal = SameClassFieldWriteSource::StringConstant { value_bci: 7 };
    let mut literal_budget = Budget::new(unlimited_annotation_test_limits());
    assert!(!field_write_source_assignable(
        &string_literal,
        &field,
        &class_scope,
        &[],
        8,
    ));
    assert!(
        !raw_field_write_source_assignable(
            &string_literal,
            b"Ljava/lang/String;",
            &[],
            8,
            &mut literal_budget,
        )
        .expect("string constant is deliberately excluded from generic field proofs")
    );
    let published_method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![raw_descriptor.clone()],
        generic_parameters: Some(published.parameters),
        method_type_parameters: Vec::new(),
    };
    assert!(!field_write_source_assignable(
        &source,
        &field,
        &class_scope,
        &[published_method],
        8,
    ));

    let published_raw_method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"Ljava/util/List;".to_vec()],
        generic_parameters: Some(vec![SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/util/List".to_vec(),
                arguments: Vec::new(),
            }],
        })]),
        method_type_parameters: Vec::new(),
    };
    assert!(field_write_source_assignable(
        &source,
        &field,
        &class_scope,
        &[published_raw_method],
        8,
    ));
    let published_raw_array_list_method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"Ljava/util/ArrayList;".to_vec()],
        generic_parameters: Some(vec![SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/util/ArrayList".to_vec(),
                arguments: Vec::new(),
            }],
        })]),
        method_type_parameters: Vec::new(),
    };
    assert!(field_write_source_assignable(
        &source,
        &field,
        &class_scope,
        &[published_raw_array_list_method.clone()],
        8,
    ));
    assert!(!field_write_source_assignable(
        &source,
        &field,
        &class_scope,
        &[published_raw_array_list_method],
        9,
    ));

    let raw_method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![raw_descriptor],
        generic_parameters: None,
        method_type_parameters: Vec::new(),
    };
    assert!(field_write_source_assignable(
        &source,
        &field,
        &class_scope,
        &[raw_method],
        8,
    ));

    let raw_array_target = SignatureType::Array(Box::new(SignatureType::Class(ClassType {
        segments: vec![ClassTypeSegment {
            binary_name: b"java/util/List".to_vec(),
            arguments: vec![TypeArgument::Exact(SignatureType::TypeVariable(
                b"T".to_vec(),
            ))],
        }],
    })));
    let array_source = SameClassFieldWriteSource::Parameter {
        method: method_identity.clone(),
        slot: 1,
    };
    let raw_array_method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"[Ljava/util/List;".to_vec()],
        generic_parameters: None,
        method_type_parameters: Vec::new(),
    };
    assert!(field_write_source_assignable(
        &array_source,
        &raw_array_target,
        &class_scope,
        &[raw_array_method],
        8,
    ));
    let published_raw_array_method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"[Ljava/util/List;".to_vec()],
        generic_parameters: Some(vec![SignatureType::Array(Box::new(SignatureType::Class(
            ClassType {
                segments: vec![ClassTypeSegment {
                    binary_name: b"java/util/List".to_vec(),
                    arguments: Vec::new(),
                }],
            },
        )))]),
        method_type_parameters: Vec::new(),
    };
    assert!(field_write_source_assignable(
        &array_source,
        &raw_array_target,
        &class_scope,
        &[published_raw_array_method],
        8,
    ));

    let shadowed_method = SameClassPublishedMethodParameters {
        method: method_identity,
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"Ljava/lang/Object;".to_vec()],
        generic_parameters: Some(vec![SignatureType::TypeVariable(b"T".to_vec())]),
        method_type_parameters: vec![TypeParameter {
            name: b"T".to_vec(),
            class_bound: None,
            interface_bounds: Vec::new(),
        }],
    };
    let class_variable_source = SameClassFieldWriteSource::Parameter {
        method: shadowed_method.method.clone(),
        slot: 1,
    };
    assert!(!field_write_source_assignable(
        &class_variable_source,
        &SignatureType::TypeVariable(b"T".to_vec()),
        &class_scope,
        &[shadowed_method],
        8,
    ));
}

#[test]
fn raw_parameter_platform_widening_rejects_invalid_utf8_name_collisions() {
    let target = SignatureType::Class(jarde_reader::signature::ClassType {
        segments: vec![jarde_reader::signature::ClassTypeSegment {
            binary_name: vec![b'f', b'o', b'o', b'/', 0x81],
            arguments: vec![jarde_reader::signature::TypeArgument::Exact(
                SignatureType::TypeVariable(b"T".to_vec()),
            )],
        }],
    });
    assert!(!raw_parameter_assignable(b"Lfoo/\x80;", &target, 8));
}

#[test]
fn published_method_type_variable_uses_only_its_matching_raw_class_bound() {
    use jarde_reader::signature::{ClassType, ClassTypeSegment, TypeArgument};

    let string = || {
        SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/lang/String".to_vec(),
                arguments: Vec::new(),
            }],
        })
    };
    let target = SignatureType::Class(ClassType {
        segments: vec![ClassTypeSegment {
            binary_name: b"java/util/Map".to_vec(),
            arguments: vec![TypeArgument::Exact(string()), TypeArgument::Exact(string())],
        }],
    });
    let method_identity = generic_void_probe().0.item.identity;
    let source = SameClassFieldWriteSource::Parameter {
        method: method_identity.clone(),
        slot: 1,
    };
    let raw_bound = TypeParameter {
        name: b"R".to_vec(),
        class_bound: Some(SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/util/HashMap".to_vec(),
                arguments: Vec::new(),
            }],
        })),
        interface_bounds: Vec::new(),
    };
    let method = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"Ljava/util/HashMap;".to_vec()],
        generic_parameters: Some(vec![SignatureType::TypeVariable(b"R".to_vec())]),
        method_type_parameters: vec![raw_bound.clone()],
    };
    assert!(field_write_source_assignable(
        &source,
        &target,
        &[],
        &[method.clone()],
        8,
    ));
    assert!(!field_write_source_assignable(
        &source,
        &target,
        &[],
        &[method.clone()],
        9,
    ));

    let parameterized_bound = TypeParameter {
        class_bound: Some(SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/util/HashMap".to_vec(),
                arguments: vec![TypeArgument::Exact(string()), TypeArgument::Exact(string())],
            }],
        })),
        ..raw_bound.clone()
    };
    let method_with_parameterized_bound = SameClassPublishedMethodParameters {
        method: method_identity.clone(),
        method_type_parameters: vec![parameterized_bound],
        ..method.clone()
    };
    assert!(!field_write_source_assignable(
        &source,
        &target,
        &[],
        &[method_with_parameterized_bound],
        8,
    ));

    let interface_only_bound = TypeParameter {
        class_bound: None,
        interface_bounds: vec![SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/util/HashMap".to_vec(),
                arguments: Vec::new(),
            }],
        })],
        ..raw_bound
    };
    let method_with_interface_bound = SameClassPublishedMethodParameters {
        method: method_identity,
        method_type_parameters: vec![interface_only_bound],
        ..method
    };
    assert!(!field_write_source_assignable(
        &source,
        &target,
        &[],
        &[method_with_interface_bound],
        8,
    ));
}

#[test]
fn field_write_source_type_walk_charges_exact_work_and_propagates_stops() {
    let mut parse_budget = Budget::new(unlimited_annotation_test_limits());
    let source_type = parse_field_signature(b"Ljava/util/List<TT;>;", &mut parse_budget)
        .expect("the parameter source type parses")
        .ty;
    let target_type = source_type.clone();
    let method_identity = generic_void_probe().0.item.identity;
    let source = SameClassFieldWriteSource::Parameter {
        method: method_identity.clone(),
        slot: 1,
    };
    let methods = [SameClassPublishedMethodParameters {
        method: method_identity,
        parameter_slots: vec![1],
        descriptor_parameters: vec![b"Ljava/util/List;".to_vec()],
        generic_parameters: Some(vec![source_type]),
        method_type_parameters: Vec::new(),
    }];
    let class_scope = [jarde_reader::signature::TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Object;".to_vec(),
    }];

    let mut exact = unlimited_annotation_test_limits();
    exact.analysis_steps = 25;
    let mut exact_budget = Budget::new(exact);
    let assignable = prove_field_write_source_assignable(
        &source,
        &target_type,
        &class_scope,
        &methods,
        8,
        &mut exact_budget,
    )
    .expect("exactly twenty-five type and lookup steps fit");
    assert!(assignable, "the parameter's published type matches");
    assert_eq!(exact_budget.usage().analysis_steps, 25);

    let mut short = unlimited_annotation_test_limits();
    short.analysis_steps = 24;
    let mut short_budget = Budget::new(short);
    assert!(matches!(
        prove_field_write_source_assignable(
            &source,
            &target_type,
            &class_scope,
            &methods,
            8,
            &mut short_budget,
        ),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AnalysisSteps,
            limit: 24,
            consumed: 24,
            ..
        })
    ));
    assert_eq!(short_budget.usage().analysis_steps, 24);

    let cancellation = crate::CancellationToken::new();
    cancellation.cancel();
    let mut cancelled =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancellation);
    assert!(matches!(
        prove_field_write_source_assignable(
            &source,
            &target_type,
            &class_scope,
            &methods,
            8,
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
    assert_eq!(cancelled.usage().analysis_steps, 0);
}

#[test]
fn incomplete_same_class_field_inventory_cannot_prove_a_field_binding() {
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let class = jarde_reader::classfile::class_facts(MEMBER_ANNOTATION_TARGET, &mut budget)
        .expect("the frozen class structure reads");
    assert!(!class.fields.is_empty());
    let facts = SameClassUseFacts {
        complete: false,
        invokes: &[],
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_field_binding(
            &class.this_class.raw().0,
            &class.fields,
            0,
            &facts,
            &mut budget,
        )
        .expect("an incomplete inventory is a refusal, not an error"),
        SameClassBinding::Unproved,
    );
}

#[test]
fn generic_constructor_field_write_requires_one_unique_instance_field_by_name() {
    fn member(name: &[u8], descriptor: &[u8], access_flags: u16) -> MemberHeader {
        let jvm_string = |raw: &[u8]| {
            serde_json::from_value::<jarde_reader::model::JvmString>(serde_json::json!({
                "raw": raw,
                "utf16": raw.iter().map(|byte| *byte as u16).collect::<Vec<_>>(),
                "escaped": String::from_utf8_lossy(raw),
            }))
            .unwrap()
        };
        MemberHeader {
            name: jvm_string(name),
            descriptor: jvm_string(descriptor),
            access_flags,
            attributes: Vec::new(),
        }
    }

    let write = GenericConstructorFieldWrite {
        bci: 9,
        owner: JvmBytes::from_unicode("Hold"),
        name: JvmBytes::from_unicode("value"),
        descriptor: JvmBytes::from_unicode("Ljava/lang/Object;"),
        parameter_slot: 1,
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert!(
        jarde_java::class_unit::channels::generic_decl::generic_constructor_field_matches_physical_field(
            &write,
            b"Hold",
            &[member(b"value", b"Ljava/lang/Object;", 0)],
            &mut budget,
        )
        .expect("one matching instance field is a proof")
    );

    for fields in [
        vec![member(b"value", b"Ljava/lang/String;", 0)],
        vec![
            member(b"value", b"Ljava/lang/Object;", 0),
            member(b"value", b"Ljava/lang/String;", 0),
        ],
        vec![member(b"value", b"Ljava/lang/Object;", ACC_STATIC)],
    ] {
        let mut budget = Budget::new(unlimited_annotation_test_limits());
        assert!(
            !jarde_java::class_unit::channels::generic_decl::generic_constructor_field_matches_physical_field(
                &write,
                b"Hold",
                &fields,
                &mut budget,
            )
            .expect("a mismatched physical field is a refusal")
        );
    }
}

#[test]
fn class_scope_constructor_gate_matches_exact_same_class_target_and_receiver() {
    fn member(name: &[u8], descriptor: &[u8]) -> MemberHeader {
        let jvm_string = |raw: &[u8]| {
            serde_json::from_value::<jarde_reader::model::JvmString>(serde_json::json!({
                "raw": raw,
                "utf16": raw.iter().map(|byte| *byte as u16).collect::<Vec<_>>(),
                "escaped": String::from_utf8_lossy(raw),
            }))
            .unwrap()
        };
        MemberHeader {
            name: jvm_string(name),
            descriptor: jvm_string(descriptor),
            access_flags: 0,
            attributes: Vec::new(),
        }
    }
    fn invoke(
        owner: &[u8],
        descriptor: &[u8],
        receiver: Option<SameClassConstructorReceiver>,
        bci: u32,
    ) -> SameClassInvokeUse {
        let physical_owner = crate::PhysicalDefinitionId {
            location: jarde_reader::model::PhysicalClassLocation::StandaloneRoot {
                snapshot: jarde_reader::model::SnapshotId("generic-call-invoke".to_owned()),
            },
            class_bytes: jarde_reader::model::ClassBytesId {
                digest: jarde_reader::model::Digest("generic-call-invoke".to_owned()),
                length: 0,
            },
            variant: jarde_reader::model::PhysicalVariant::Base,
        };
        SameClassInvokeUse {
            caller: "caller()V".to_owned(),
            physical_caller: PhysicalMethodId {
                owner: physical_owner,
                name: crate::JvmBytes(b"caller".to_vec()),
                descriptor: crate::JvmBytes(b"()V".to_vec()),
            },
            bci,
            opcode: 0xb7,
            owner: owner.to_vec(),
            name: b"<init>".to_vec(),
            descriptor: descriptor.to_vec(),
            argument_values: Vec::new(),
            receiver_value: None,
            result_value: None,
            argument_value_facts: Vec::new(),
            receiver_value_fact: None,
            result_value_fact: None,
            ssa_operands_complete: false,
            constructor_receiver: receiver,
        }
    }

    let target = member(b"<init>", b"(Ljava/lang/Object;)V");
    for (receiver, expected) in [
        (
            Some(SameClassConstructorReceiver::UninitializedThis),
            Some(11),
        ),
        (Some(SameClassConstructorReceiver::Unknown), Some(11)),
        (None, Some(11)),
        (Some(SameClassConstructorReceiver::NewObject), None),
    ] {
        let invokes = [invoke(b"pkg/Hold", b"(Ljava/lang/Object;)V", receiver, 11)];
        let facts = SameClassUseFacts {
            complete: true,
            invokes: &invokes,
            field_uses: &[],
            member_refs: &[],
        };
        let mut budget = Budget::new(unlimited_annotation_test_limits());
        assert_eq!(
            unproved_same_class_this_delegate_bci(b"pkg/Hold", &target, &facts, &mut budget,)
                .expect("bounded invocation scan succeeds"),
            expected,
        );
    }

    let invokes = [
        invoke(
            b"pkg/Other",
            b"(Ljava/lang/Object;)V",
            Some(SameClassConstructorReceiver::UninitializedThis),
            21,
        ),
        invoke(
            b"pkg/Hold",
            b"(Ljava/lang/String;)V",
            Some(SameClassConstructorReceiver::UninitializedThis),
            22,
        ),
    ];
    let facts = SameClassUseFacts {
        complete: true,
        invokes: &invokes,
        field_uses: &[],
        member_refs: &[],
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert_eq!(
        unproved_same_class_this_delegate_bci(b"pkg/Hold", &target, &facts, &mut budget,)
            .expect("bounded invocation scan succeeds"),
        None,
    );
}

#[test]
fn generic_call_components_are_callee_first_and_cycles_are_rejected() {
    let candidates = [0, 1, 2, 3];
    let dependencies = [
        GenericCallDependency {
            caller: 0,
            callee: 1,
        },
        GenericCallDependency {
            caller: 1,
            callee: 2,
        },
        GenericCallDependency {
            caller: 2,
            callee: 1,
        },
    ];
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let components = generic_call_components(&candidates, &dependencies, &mut budget)
        .expect("finite graph planning is bounded");
    assert_eq!(components.len(), 2);
    assert_eq!(components[0].members, [0, 1, 2]);
    assert_eq!(components[0].order, None);
    assert_eq!(components[1].members, [3]);
    assert_eq!(components[1].order.as_deref(), Some([3].as_slice()));

    let dependencies = [
        GenericCallDependency {
            caller: 0,
            callee: 1,
        },
        GenericCallDependency {
            caller: 1,
            callee: 2,
        },
    ];
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let components = generic_call_components(&candidates, &dependencies, &mut budget)
        .expect("finite graph planning is bounded");
    assert_eq!(components[0].order.as_deref(), Some([2, 1, 0].as_slice()));
}

#[test]
fn generic_call_components_meter_dense_fan_in_and_honor_cancellation() {
    let callee_count = 8usize;
    let caller_count = 8usize;
    let candidates = (0..callee_count + caller_count).collect::<Vec<_>>();
    let dependencies = (callee_count..callee_count + caller_count)
        .flat_map(|caller| {
            (0..callee_count).map(move |callee| GenericCallDependency { caller, callee })
        })
        .collect::<Vec<_>>();

    let mut constrained_limits = unlimited_annotation_test_limits();
    // The input-manifest precharge alone cannot also fund the graph's processing passes.
    constrained_limits.analysis_steps =
        u64::try_from(candidates.len().saturating_add(dependencies.len())).unwrap_or(u64::MAX);
    let mut constrained_budget = Budget::new(constrained_limits);
    assert!(matches!(
        generic_call_components(&candidates, &dependencies, &mut constrained_budget),
        Err(Error::BudgetExceeded {
            dimension: crate::BudgetDimension::AnalysisSteps,
            ..
        })
    ));

    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let components = generic_call_components(&candidates, &dependencies, &mut budget)
        .expect("a fully budgeted dense fan-in graph is ordered");
    assert_eq!(components.len(), 1);
    let expected_order = (0..callee_count + caller_count).collect::<Vec<_>>();
    assert_eq!(
        components[0].order.as_deref(),
        Some(expected_order.as_slice())
    );

    let cancellation = crate::CancellationToken::new();
    cancellation.cancel();
    let mut cancelled_budget =
        Budget::with_cancellation_token(unlimited_annotation_test_limits(), cancellation);
    assert!(matches!(
        generic_call_components(&candidates, &dependencies, &mut cancelled_budget),
        Err(Error::Cancelled { .. })
    ));
}

#[test]
fn generic_call_substitution_preserves_binders_bounds_and_arrays() {
    use jarde_reader::signature::{ClassType, ClassTypeSegment};

    let class_parameters = vec![TypeParameter {
        name: b"T".to_vec(),
        class_bound: Some(SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/lang/Number".to_vec(),
                arguments: Vec::new(),
            }],
        })),
        interface_bounds: vec![SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/lang/Runnable".to_vec(),
                arguments: Vec::new(),
            }],
        })],
    }];
    let class_scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let owner = PhysicalDefinitionId {
        location: jarde_reader::model::PhysicalClassLocation::StandaloneRoot {
            snapshot: jarde_reader::model::SnapshotId("generic-call-binder".to_owned()),
        },
        class_bytes: jarde_reader::model::ClassBytesId {
            digest: jarde_reader::model::Digest("generic-call-binder".to_owned()),
            length: 0,
        },
        variant: jarde_reader::model::PhysicalVariant::Base,
    };
    let identity = PhysicalMethodId {
        owner: owner.clone(),
        name: crate::JvmBytes(b"identity".to_vec()),
        descriptor: crate::JvmBytes(b"(Ljava/lang/Number;)Ljava/lang/Number;".to_vec()),
    };
    let caller = PhysicalMethodId {
        owner,
        name: crate::JvmBytes(b"relay".to_vec()),
        descriptor: crate::JvmBytes(b"(Ljava/lang/Number;)Ljava/lang/Number;".to_vec()),
    };
    let bound = |name: &[u8]| TypeParameter {
        name: name.to_vec(),
        class_bound: Some(SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/lang/Number".to_vec(),
                arguments: Vec::new(),
            }],
        })),
        interface_bounds: vec![SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/lang/Runnable".to_vec(),
                arguments: Vec::new(),
            }],
        })],
    };
    let callee = SameClassGenericMethodContract {
        method: identity.clone(),
        method_parameters: vec![bound(b"U")],
        parameters: vec![SignatureType::TypeVariable(b"U".to_vec())],
        result: Some(SignatureType::TypeVariable(b"U".to_vec())),
    };
    let actual = SameClassGenericArgumentSource {
        caller: caller.clone(),
        origin: SameClassGenericArgumentOrigin::Formal { slot: 1 },
        source_type: SignatureType::TypeVariable(b"T".to_vec()),
        caller_method_parameters: Vec::new(),
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    let substitution = prove_same_class_generic_substitution(
        &class_scope,
        &class_parameters,
        &callee,
        &[actual],
        &mut budget,
    )
    .expect("the direct binder proof is bounded")
    .expect("the matching class intersection bounds satisfy U");
    assert_eq!(
        substitution.method_arguments,
        [SignatureType::TypeVariable(b"T".to_vec())]
    );

    let shadowed = SameClassGenericArgumentSource {
        caller: caller.clone(),
        origin: SameClassGenericArgumentOrigin::Formal { slot: 1 },
        source_type: SignatureType::TypeVariable(b"T".to_vec()),
        caller_method_parameters: vec![bound(b"T")],
    };
    let class_target = SameClassGenericMethodContract {
        method: identity.clone(),
        method_parameters: Vec::new(),
        parameters: vec![SignatureType::TypeVariable(b"T".to_vec())],
        result: Some(SignatureType::TypeVariable(b"T".to_vec())),
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert!(
        prove_same_class_generic_substitution(
            &class_scope,
            &class_parameters,
            &class_target,
            &[shadowed],
            &mut budget,
        )
        .expect("the binder mismatch is an ordinary refusal")
        .is_none()
    );

    let array_contract = SameClassGenericMethodContract {
        method: identity,
        method_parameters: Vec::new(),
        parameters: vec![SignatureType::Array(Box::new(SignatureType::TypeVariable(
            b"T".to_vec(),
        )))],
        result: Some(SignatureType::Array(Box::new(SignatureType::TypeVariable(
            b"T".to_vec(),
        )))),
    };
    let array_source = SameClassGenericArgumentSource {
        caller,
        origin: SameClassGenericArgumentOrigin::Formal { slot: 1 },
        source_type: SignatureType::Array(Box::new(SignatureType::TypeVariable(b"T".to_vec()))),
        caller_method_parameters: Vec::new(),
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert!(
        prove_same_class_generic_substitution(
            &class_scope,
            &class_parameters,
            &array_contract,
            &[array_source],
            &mut budget,
        )
        .expect("array binder proof is bounded")
        .is_some()
    );
}

#[test]
fn complete_body_primitive_result_requires_exact_signature_and_descriptor_type() {
    use jarde_java::ast::Type;
    let parsed = SignatureType::Base(b'Z');
    assert!(ordinary_primitive_result_matches(
        &Type::Boolean,
        Some(&parsed),
        Some("boolean"),
        Some("boolean")
    ));
    assert!(!ordinary_primitive_result_matches(
        &Type::Int,
        Some(&parsed),
        Some("int"),
        Some("int")
    ));
    assert!(!ordinary_primitive_result_matches(
        &Type::Boolean,
        Some(&parsed),
        Some("boolean"),
        Some("int")
    ));
    assert!(!ordinary_primitive_result_matches(
        &Type::Boolean,
        Some(&SignatureType::Base(b'I')),
        Some("boolean"),
        Some("boolean")
    ));
    assert!(!ordinary_primitive_result_matches(
        &Type::Boolean,
        None,
        Some("boolean"),
        Some("boolean")
    ));
}
