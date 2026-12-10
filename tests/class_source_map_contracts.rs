//! Public `ClassSourceMap` binding, evidence-invariance, output-stop, and `MethodBodyOrigin`
//! placement contracts through `Engine::class_source_with_evidence`.

mod common;

use common::{
    ScratchDir, compile_java8, compile_single_class, non_comment_text, open_snapshot,
    recover_class_source, store_jar,
};
use jarde::*;
use std::fs;

const SHAPE_ROOT: &[u8] = include_bytes!("fixtures/em01-member-pair/Shape.class");
const SHAPE_A: &[u8] = include_bytes!("fixtures/em01-member-pair/Shape$A.class");
const SHAPE_I: &[u8] = include_bytes!("fixtures/em01-member-pair/Shape$I.class");

const GENERIC_ROOT: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/em01-generic-member/Generic.class"
);
const GENERIC_A: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/em01-generic-member/Generic$A.class"
);

const HOLDER: &[u8] = include_bytes!("fixtures/dt22-nested-annotation/Holder.class");
const HOLDER_A: &[u8] = include_bytes!("fixtures/dt22-nested-annotation/Holder$A.class");
const DOLLAR_A: &[u8] = include_bytes!("fixtures/dt22-nested-annotation/Dollar$A.class");

fn shape_jar() -> Vec<u8> {
    store_jar(&[
        (b"em01/Shape.class", SHAPE_ROOT),
        (b"em01/Shape$A.class", SHAPE_A),
        (b"em01/Shape$I.class", SHAPE_I),
    ])
}

fn generic_jar() -> Vec<u8> {
    store_jar(&[
        (b"em01/Generic.class", GENERIC_ROOT),
        (b"em01/Generic$A.class", GENERIC_A),
    ])
}

fn holder_jar() -> Vec<u8> {
    store_jar(&[
        (b"dt22/Holder.class", HOLDER),
        (b"dt22/Holder$A.class", HOLDER_A),
        (b"dt22/Dollar$A.class", DOLLAR_A),
    ])
}

fn assert_map_bound_to_text(report: &ClassSourceReport) {
    assert_eq!(
        report.class_map.digest(),
        *blake3::hash(report.text.as_bytes()).as_bytes()
    );
    for record in report.class_map.records() {
        assert!(record.start <= record.end);
        assert!(
            report.text.get(record.start..record.end).is_some(),
            "class_map span {}..{} is not a valid UTF-8 slice",
            record.start,
            record.end
        );
    }
}

fn recovered_method<'a>(
    report: &'a ClassSourceReport,
    name: &[u8],
) -> (&'a ClassSourceMethod, &'a RecoveryReport) {
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0.as_slice() == name)
        .unwrap_or_else(|| panic!("missing method {}", String::from_utf8_lossy(name)));
    let ClassSourceOutcome::Recovered {
        report: recovery, ..
    } = &method.outcome
    else {
        panic!("method is not Recovered: {:?}", method.outcome);
    };
    (method, recovery)
}

fn strip_uniform_indent(slice: &str, depth: usize) -> Option<String> {
    let pad = "    ".repeat(depth);
    let mut out = String::with_capacity(slice.len());
    for line in slice.split_inclusive('\n') {
        if line.trim_end_matches('\n').is_empty() {
            out.push_str(line);
        } else {
            out.push_str(line.strip_prefix(pad.as_str())?);
        }
    }
    Some(out)
}

#[test]
fn class_map_is_bound_to_the_published_text() {
    let bytes = compile_single_class(
        "map-binding",
        "MapHost.java",
        "public class MapHost { static int value() { return 4; } }\n",
        "MapHost.class",
    );
    let snapshot = open_snapshot(bytes);
    let full = recover_class_source(
        &snapshot,
        "MapHost",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::all(),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(full.execution, ExecutionReport::Complete { .. }));
    assert_map_bound_to_text(&full);
    let essential = recover_class_source(
        &snapshot,
        "MapHost",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(essential.text.as_bytes(), full.text.as_bytes());
    assert_map_bound_to_text(&essential);
}

#[test]
fn essential_and_source_map_publish_identical_text_bytes() {
    let source_map =
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    // Plain single class
    let plain_bytes = compile_single_class(
        "plain-map-bytes",
        "PlainMap.java",
        "public class PlainMap {\n    static int value() { return 7; }\n}\n",
        "PlainMap.class",
    );
    let plain_snap = open_snapshot(plain_bytes);
    let plain_ess = recover_class_source(
        &plain_snap,
        "PlainMap",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let plain_map = recover_class_source(
        &plain_snap,
        "PlainMap",
        EnvironmentPolicy::SingleClass,
        &source_map,
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(plain_ess.text.as_bytes(), plain_map.text.as_bytes());

    // Generic static member class
    let generic_snap = open_snapshot(generic_jar());
    let gen_ess = recover_class_source(
        &generic_snap,
        "em01/Generic",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let gen_map = recover_class_source(
        &generic_snap,
        "em01/Generic",
        EnvironmentPolicy::PlainJar,
        &source_map,
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(gen_ess.text.as_bytes(), gen_map.text.as_bytes());

    // Nested annotation class
    let holder_snap = open_snapshot(holder_jar());
    let ann_ess = recover_class_source(
        &holder_snap,
        "dt22/Holder",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let ann_map = recover_class_source(
        &holder_snap,
        "dt22/Holder",
        EnvironmentPolicy::PlainJar,
        &source_map,
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(ann_ess.text.as_bytes(), ann_map.text.as_bytes());
}

#[test]
fn declaration_pair_class_map_and_output_accounting() {
    let snapshot = open_snapshot(shape_jar());
    let essential = recover_class_source(
        &snapshot,
        "em01/Shape",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(
        essential.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_map_bound_to_text(&essential);

    let mapped = recover_class_source(
        &snapshot,
        "em01/Shape",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(mapped.text.as_bytes(), essential.text.as_bytes());
    assert_map_bound_to_text(&mapped);

    let ClassSourceMemberFamily::PreparedPair {
        members,
        projection: ClassSourceMemberProjection::Projected { derived },
    } = &essential.member_family
    else {
        panic!(
            "expected projected declaration pair: {:?}",
            essential.member_family
        );
    };
    assert_eq!(derived.len(), 6);
    assert!(
        derived
            .iter()
            .all(|record| record.kind != MemberFamilyDerivedKind::MethodBodyOrigin)
    );
    for record in derived {
        assert!(essential.class_map.records().contains(record));
    }
    for record in essential.class_map.records() {
        if !derived.contains(record) {
            assert_eq!(record.kind, MemberFamilyDerivedKind::MethodBodyOrigin);
        }
    }
    for member in members.iter() {
        for method in &member.child.methods {
            if method.item.identity.name.0 == b"<init>" {
                continue;
            }
            let declaration = method.declaration.as_deref().expect("method declaration");
            let mut matching = derived.iter().filter(|record| {
                record.kind == MemberFamilyDerivedKind::MemberMethodDeclaration
                    && record.anchors.iter().any(|anchor| {
                        matches!(
                            anchor,
                            MemberFamilyPhysicalAnchor::MethodSignature { method: identity }
                                if identity == &method.item.identity
                        )
                    })
            });
            let record = matching.next().expect("one method declaration record");
            assert!(matching.next().is_none());
            assert_eq!(
                essential.text.get(record.start..record.end),
                Some(declaration)
            );
        }
    }

    let already: usize = members
        .iter()
        .flat_map(|member| member.child.methods.iter())
        .filter(|method| method.item.identity.name.0 != b"<init>")
        .map(|method| method.text.len())
        .sum();
    assert!(already > 0);
    assert_eq!(
        blake3::hash(essential.text.as_bytes()).to_hex().as_str(),
        "3b01064fbf8e0f2a76443dc5710d04134d11790b20a8e544ae77c3ffc812e382"
    );
    assert!(essential.usage.output_bytes > 0);
}

#[test]
fn class_map_keeps_both_class_definition_anchors_and_drops_unpublished_on_output_stop() {
    let snapshot = open_snapshot(generic_jar());
    let full = recover_class_source(
        &snapshot,
        "em01/Generic",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(full.execution, ExecutionReport::Complete { .. }));
    assert_map_bound_to_text(&full);

    let ClassSourceMemberFamily::Prepared {
        child,
        projection: ClassSourceMemberProjection::Projected { derived },
        ..
    } = &full.member_family
    else {
        panic!(
            "expected projected generic member: {:?}",
            full.member_family
        );
    };
    let decls: Vec<_> = derived
        .iter()
        .filter(|record| record.kind == MemberFamilyDerivedKind::MemberClassDeclaration)
        .collect();
    assert_eq!(decls.len(), 1);
    let defs: Vec<_> = decls[0]
        .anchors
        .iter()
        .filter_map(|anchor| match anchor {
            MemberFamilyPhysicalAnchor::ClassDefinition { definition } => Some(definition),
            _ => None,
        })
        .collect();
    assert_eq!(defs.len(), 2);
    assert_ne!(defs[0], defs[1]);
    assert!(defs.contains(&&child.class) && defs.contains(&&full.class));
    assert!(full.class_map.records().contains(decls[0]));

    let mut limits = task_limits(&[]).unwrap();
    limits.output_bytes = full.usage.output_bytes - 1;
    let stopped = recover_class_source(
        &snapshot,
        "em01/Generic",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut Budget::new(limits),
    );
    assert!(!matches!(
        stopped.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(!matches!(
        stopped.member_family,
        ClassSourceMemberFamily::Prepared {
            projection: ClassSourceMemberProjection::Projected { .. },
            ..
        }
    ));
    assert!(!non_comment_text(&stopped.text).contains("class A<T>"));
    assert_map_bound_to_text(&stopped);
    for record in stopped.class_map.records() {
        assert!(!stopped.text[record.start..record.end].contains("class A<T>"));
    }
}

#[test]
fn twin_return_spans_stay_inside_their_own_bodies() {
    let bytes = compile_single_class(
        "twin-return",
        "TwinReturn.java",
        "public class TwinReturn {\n    static int a() { return 1; }\n    static int b() { return 1; }\n}\n",
        "TwinReturn.class",
    );
    let snapshot = open_snapshot(bytes);
    let report = recover_class_source(
        &snapshot,
        "TwinReturn",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert_map_bound_to_text(&report);

    for name in [b"a".as_slice(), b"b".as_slice()] {
        let (_, recovery) = recovered_method(&report, name);
        assert!(!recovery.source_map.segments().is_empty());
        for seg in recovery.source_map.segments() {
            assert!(seg.start() <= seg.end());
            assert!(recovery.text.get(seg.start()..seg.end()).is_some());
        }
    }

    let mut hits = report.text.match_indices("return 1").map(|(at, _)| at);
    let first = hits.next().expect("first return 1");
    let second = hits.next().expect("second return 1");
    for record in report.class_map.records() {
        let covers = |at: usize| record.start <= at && at < record.end;
        assert!(!(covers(first) && covers(second)));
    }
}

#[test]
fn method_body_origins_match_recovery_segments_for_single_line_and_multiline_methods() {
    let single_bytes = compile_single_class(
        "placed-map",
        "PlacedMap.java",
        "public class PlacedMap { static int a() { return 1; } }\n",
        "PlacedMap.class",
    );
    let single_snap = open_snapshot(single_bytes);
    let single = recover_class_source(
        &single_snap,
        "PlacedMap",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(single.execution, ExecutionReport::Complete { .. }));
    assert_map_bound_to_text(&single);
    let (method_a, recovery_a) = recovered_method(&single, b"a");
    let first_seg = recovery_a
        .source_map
        .segments()
        .first()
        .expect("non-empty source map");
    let expected_slice = first_seg.text(&recovery_a.text);
    let matching = single.class_map.records().iter().find(|record| {
        record.kind == MemberFamilyDerivedKind::MethodBodyOrigin
            && single.text.get(record.start..record.end) == Some(expected_slice)
            && record.anchors.iter().any(|anchor| {
                matches!(
                    anchor,
                    MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
                        if method == &method_a.item.identity
                            && *bci == first_seg.origin().primary().bci()
                )
            })
    });
    assert!(
        matching.is_some(),
        "expected MethodBodyOrigin for `{expected_slice}`"
    );

    // Multiline recovery segment
    let multi_bytes = compile_single_class(
        "two-lines",
        "TwoLines.java",
        "public class TwoLines {\n    static int a() {\n        int x = 1;\n        return x;\n    }\n}\n",
        "TwoLines.class",
    );
    let multi_snap = open_snapshot(multi_bytes);
    let multi_map = recover_class_source(
        &multi_snap,
        "TwoLines",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    let multi_ess = recover_class_source(
        &multi_snap,
        "TwoLines",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(multi_map.text.as_bytes(), multi_ess.text.as_bytes());
    assert_map_bound_to_text(&multi_map);

    let (multi_method, multi_rec) = recovered_method(&multi_map, b"a");
    let mut saw_newline = false;
    for seg in multi_rec.source_map.segments() {
        let seg_text = seg.text(&multi_rec.text);
        if !seg_text.contains('\n') {
            continue;
        }
        saw_newline = true;
        let matched = multi_map.class_map.records().iter().any(|record| {
            if record.kind != MemberFamilyDerivedKind::MethodBodyOrigin {
                return false;
            }
            let Some(slice) = multi_map.text.get(record.start..record.end) else {
                return false;
            };
            let matches_text = [1usize, 2usize]
                .into_iter()
                .any(|depth| strip_uniform_indent(slice, depth).as_deref() == Some(seg_text));
            matches_text
                && record.anchors.iter().any(|anchor| {
                    matches!(
                        anchor,
                        MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
                            if method == &multi_method.item.identity
                                && *bci == seg.origin().primary().bci()
                    )
                })
        });
        assert!(
            matched,
            "missing MethodBodyOrigin for multiline segment:\n{seg_text}"
        );
    }
    assert!(
        saw_newline,
        "expected at least one multiline recovery segment"
    );
}

#[test]
fn method_body_origin_survives_nested_annotation() {
    let dir = ScratchDir::new("hold-origin");
    compile_java8(
        dir.path(),
        &[(
            "HoldOrigin.java",
            "public class HoldOrigin {\n    static int a() { return 1; }\n    @interface Mark {\n        float value() default 1.0f;\n    }\n}\n",
        )],
        false,
    );
    let outer = fs::read(dir.path().join("HoldOrigin.class")).unwrap();
    let inner = fs::read(dir.path().join("HoldOrigin$Mark.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[
        (b"HoldOrigin.class", outer.as_slice()),
        (b"HoldOrigin$Mark.class", inner.as_slice()),
    ]));

    let essential = recover_class_source(
        &snapshot,
        "HoldOrigin",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let mapped = recover_class_source(
        &snapshot,
        "HoldOrigin",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(
        essential.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(matches!(mapped.execution, ExecutionReport::Complete { .. }));
    assert_eq!(mapped.text.as_bytes(), essential.text.as_bytes());
    assert_map_bound_to_text(&mapped);
    assert!(matches!(
        mapped.nested_annotation_family,
        ClassSourceNestedAnnotationFamily::Prepared {
            projection: ClassSourceNestedAnnotationProjection::Projected { .. },
            ..
        }
    ));
    let body = non_comment_text(&mapped.text);
    assert!(body.contains("return 1") && body.contains("@interface Mark"));

    let (method_a, recovery_a) = recovered_method(&mapped, b"a");
    let has_origin = recovery_a.source_map.segments().iter().any(|seg| {
        let seg_text = seg.text(&recovery_a.text);
        mapped.class_map.records().iter().any(|record| {
            record.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                && mapped.text.get(record.start..record.end) == Some(seg_text)
                && record.anchors.iter().any(|anchor| {
                    matches!(
                        anchor,
                        MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
                            if method == &method_a.item.identity
                                && *bci == seg.origin().primary().bci()
                    )
                })
        })
    });
    assert!(
        has_origin,
        "expected MethodBodyOrigin for method `a` to survive nested annotation insertion"
    );
}
