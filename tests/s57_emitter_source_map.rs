//! Public Engine acceptance gate for S5-6.7 (`tasks.md` 6.7 / A5.4):
//! single-pass structured `ClassSourceMap` bound to `blake3(report.text)` with `MetadataOrigin`,
//! `MethodBciOrigin` (`MethodBodyOrigin`), multi-physical-owner `DerivedOrigin`, duplicate
//! snippets, nested indentation, non-ASCII and 4-byte non-BMP supplementary UTF-8 characters,
//! explicit gaps, mapping budget truncation, and byte-identical text across evidence selections.

mod common;

use common::{
    ScratchDir, compile_java8, compile_single_class, non_comment_text, open_snapshot,
    recover_class_source, store_jar,
};
use jarde::*;
use std::fs;

fn assert_full_class_map_bound(report: &ClassSourceReport) {
    assert_eq!(
        report.class_map.digest(),
        *blake3::hash(report.text.as_bytes()).as_bytes(),
        "class_map BLAKE3 digest must match published text"
    );
    for record in report.class_map.records() {
        assert!(record.start <= record.end);
        assert!(
            report.text.get(record.start..record.end).is_some(),
            "record {:?} span {}..{} is not a valid UTF-8 slice of text (len={})",
            record.kind,
            record.start,
            record.end,
            report.text.len()
        );
    }
    for meta in report.class_map.metadata() {
        assert!(meta.start <= meta.end);
        assert!(
            report.text.get(meta.start..meta.end).is_some(),
            "metadata {:?} span {}..{} is not a valid UTF-8 slice of text (len={})",
            meta.kind,
            meta.start,
            meta.end,
            report.text.len()
        );
    }
    for gap in report.class_map.gaps() {
        if let Some(range) = &gap.range {
            assert!(range.start <= range.end);
            assert!(
                report.text.get(range.start..range.end).is_some(),
                "gap {:?} span {}..{} is not a valid UTF-8 slice of text (len={})",
                gap.kind,
                range.start,
                range.end,
                report.text.len()
            );
        }
    }
}

#[test]
fn metadata_bci_and_multi_owner_derived_origins_survive_post_edits_with_evidence_invariance() {
    let dir = ScratchDir::new("s57-meta-bci-derived");
    compile_java8(
        dir.path(),
        &[(
            "OverrideHost.java",
            r#"
class BaseHost {
    int compute(int x) { return x; }
}
public class OverrideHost extends BaseHost {
    int counter;
    int compute(int x) { return x + 1; }
    int twinA(int x) { return x + 1; }
    int twinB(int x) { return x + 1; }
}
"#,
        )],
        false,
    );
    let base = fs::read(dir.path().join("BaseHost.class")).unwrap();
    let host = fs::read(dir.path().join("OverrideHost.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[
        (b"BaseHost.class", base.as_slice()),
        (b"OverrideHost.class", host.as_slice()),
    ]));

    let essential = recover_class_source(
        &snapshot,
        "OverrideHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let mapped = recover_class_source(
        &snapshot,
        "OverrideHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    let all = recover_class_source(
        &snapshot,
        "OverrideHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut task_budget(&[]).unwrap(),
    );

    assert!(matches!(
        essential.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(matches!(mapped.execution, ExecutionReport::Complete { .. }));
    assert!(matches!(all.execution, ExecutionReport::Complete { .. }));

    // Toggling SourceMap / all changes zero bytes of published text.
    assert_eq!(essential.text.as_bytes(), mapped.text.as_bytes());
    assert_eq!(mapped.text.as_bytes(), all.text.as_bytes());
    assert!(
        mapped.text.contains("@Override"),
        "direct override should commit:\n{}",
        mapped.text
    );

    // Explicit state separation: NotRequested vs Complete.
    assert_eq!(
        essential.class_map.state(),
        &ClassSourceMapState::NotRequested
    );
    assert!(essential.class_map.metadata().is_empty());
    assert!(essential.class_map.gaps().is_empty());
    assert_full_class_map_bound(&essential);

    assert_eq!(mapped.class_map.state(), &ClassSourceMapState::Complete);
    assert_eq!(all.class_map.state(), &ClassSourceMapState::Complete);
    assert_full_class_map_bound(&mapped);
    assert_full_class_map_bound(&all);

    // MetadataOrigin covers ClassHeader, FieldDeclaration, and MethodDeclaration (zero fabricated BCI).
    let header_meta = mapped
        .class_map
        .metadata()
        .iter()
        .find(|m| m.kind == ClassSourceMetadataKind::ClassHeader)
        .expect("ClassHeader metadata origin");
    assert!(
        mapped.text[header_meta.start..header_meta.end].contains("public class OverrideHost"),
        "ClassHeader slice: {:?}",
        &mapped.text[header_meta.start..header_meta.end]
    );
    assert!(matches!(
        header_meta.anchor,
        MemberFamilyPhysicalAnchor::ClassDefinition { ref definition } if definition == &mapped.class
    ));

    let field_meta = mapped
        .class_map
        .metadata()
        .iter()
        .find(|m| m.kind == ClassSourceMetadataKind::FieldDeclaration)
        .expect("FieldDeclaration metadata origin");
    assert!(
        mapped.text[field_meta.start..field_meta.end].contains("int counter;"),
        "FieldDeclaration slice: {:?}",
        &mapped.text[field_meta.start..field_meta.end]
    );

    let method_metas: Vec<_> = mapped
        .class_map
        .metadata()
        .iter()
        .filter(|m| m.kind == ClassSourceMetadataKind::MethodDeclaration)
        .collect();
    assert!(
        method_metas.len() >= 4,
        "expected >=4 method metadata origins (<init>, compute, twinA, twinB), got {}",
        method_metas.len()
    );
    for meta in &method_metas {
        assert!(matches!(
            meta.anchor,
            MemberFamilyPhysicalAnchor::MethodSignature { .. }
        ));
    }

    // MethodBodyOrigin survives post-assembly `@Override` insertion and distinguishes twinA vs twinB.
    let body_origins_for = |name: &[u8]| -> Vec<&MemberFamilyDerivedProjection> {
        let method = mapped
            .methods
            .iter()
            .find(|m| m.item.name.raw().0.as_slice() == name)
            .expect("method present");
        mapped
            .class_map
            .records()
            .iter()
            .filter(|rec| {
                rec.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                    && rec.anchors.iter().any(|a| {
                        matches!(
                            a,
                            MemberFamilyPhysicalAnchor::MethodPoint { method: id, .. }
                                if id == &method.item.identity
                        )
                    })
            })
            .collect()
    };
    let compute_origins = body_origins_for(b"compute");
    let twin_a_origins = body_origins_for(b"twinA");
    let twin_b_origins = body_origins_for(b"twinB");
    assert!(
        !compute_origins.is_empty(),
        "MethodBodyOrigin for compute must survive @Override insertion"
    );
    assert!(!twin_a_origins.is_empty());
    assert!(!twin_b_origins.is_empty());
    assert!(
        twin_a_origins.iter().all(|a| twin_b_origins
            .iter()
            .all(|b| a.end <= b.start || b.end <= a.start)),
        "duplicate method bodies twinA/twinB must never overlap coordinates"
    );
    assert!(
        twin_a_origins
            .iter()
            .any(|rec| mapped.text[rec.start..rec.end].contains("return arg1 + 1")),
        "twinA MethodBodyOrigin should slice its exact statement"
    );
    assert!(
        twin_b_origins
            .iter()
            .any(|rec| mapped.text[rec.start..rec.end].contains("return arg1 + 1")),
        "twinB MethodBodyOrigin should slice its exact statement"
    );
}

#[test]
fn non_ascii_four_byte_supplementary_utf8_and_nested_folding_never_misalign_coordinates() {
    let dir = ScratchDir::new("s57-utf8-non-bmp-nested");
    compile_java8(
        dir.path(),
        &[(
            "Utf8Host.java",
            r#"
public class Utf8Host {
    static final String TAG_ZH = "中文标签-\uD801\uDC00-\uD83D\uDE00";

    static String echoFirst(String s) {
        String prefix = "前缀\uD801\uDC00";
        return prefix + s;
    }

    static String echoSecond(String s) {
        String prefix = "前缀\uD801\uDC00";
        return prefix + s;
    }

    public static class NestedUtf8 {
        static String innerEcho(String s) {
            String prefix = "前缀\uD801\uDC00";
            return prefix + s;
        }
    }
}
"#,
        )],
        false,
    );
    let host = fs::read(dir.path().join("Utf8Host.class")).unwrap();
    let inner = fs::read(dir.path().join("Utf8Host$NestedUtf8.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[
        (b"Utf8Host.class", host.as_slice()),
        (b"Utf8Host$NestedUtf8.class", inner.as_slice()),
    ]));

    let essential = recover_class_source(
        &snapshot,
        "Utf8Host",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let mapped = recover_class_source(
        &snapshot,
        "Utf8Host",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        &mut task_budget(&[]).unwrap(),
    );
    let all = recover_class_source(
        &snapshot,
        "Utf8Host",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut task_budget(&[]).unwrap(),
    );

    assert!(matches!(mapped.execution, ExecutionReport::Complete { .. }));
    assert_eq!(essential.text.as_bytes(), mapped.text.as_bytes());
    assert_eq!(mapped.text.as_bytes(), all.text.as_bytes());
    assert!(
        mapped.text.contains('\u{10400}') && mapped.text.contains('\u{1F600}'),
        "published text must retain 4-byte non-BMP characters:\n{}",
        mapped.text
    );
    assert!(
        non_comment_text(&mapped.text).contains("class NestedUtf8"),
        "nested static class must fold:\n{}",
        mapped.text
    );
    assert_full_class_map_bound(&mapped);
    assert_eq!(mapped.class_map.state(), &ClassSourceMapState::Complete);

    // Multi-physical-owner DerivedOrigin for the folded nested class must anchor BOTH child & root.
    let nested_decl = mapped
        .class_map
        .records()
        .iter()
        .find(|rec| rec.kind == MemberFamilyDerivedKind::MemberClassDeclaration)
        .expect("MemberClassDeclaration derived record for folded NestedUtf8");
    let class_defs: Vec<_> = nested_decl
        .anchors
        .iter()
        .filter_map(|a| match a {
            MemberFamilyPhysicalAnchor::ClassDefinition { definition } => Some(definition),
            _ => None,
        })
        .collect();
    assert_eq!(
        class_defs.len(),
        2,
        "folded nested declaration must preserve both child and root physical owners"
    );
    assert_ne!(class_defs[0], class_defs[1]);
    assert!(mapped.text[nested_decl.start..nested_decl.end].contains("class NestedUtf8"));

    // Duplicate non-BMP methods keep distinct non-overlapping UTF-8 spans.
    let first_method = mapped
        .methods
        .iter()
        .find(|m| m.item.name.raw().0.as_slice() == b"echoFirst")
        .unwrap();
    let second_method = mapped
        .methods
        .iter()
        .find(|m| m.item.name.raw().0.as_slice() == b"echoSecond")
        .unwrap();
    let first_spans: Vec<_> = mapped
        .class_map
        .records()
        .iter()
        .filter(|rec| {
            rec.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                && rec.anchors.iter().any(|a| {
                    matches!(a, MemberFamilyPhysicalAnchor::MethodPoint { method, .. } if method == &first_method.item.identity)
                })
        })
        .collect();
    let second_spans: Vec<_> = mapped
        .class_map
        .records()
        .iter()
        .filter(|rec| {
            rec.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                && rec.anchors.iter().any(|a| {
                    matches!(a, MemberFamilyPhysicalAnchor::MethodPoint { method, .. } if method == &second_method.item.identity)
                })
        })
        .collect();
    assert!(!first_spans.is_empty() && !second_spans.is_empty());
    assert!(
        first_spans
            .iter()
            .any(|rec| mapped.text[rec.start..rec.end].contains('\u{10400}')),
        "echoFirst MethodBodyOrigin must slice 4-byte non-BMP string literal cleanly"
    );
    assert!(
        second_spans
            .iter()
            .any(|rec| mapped.text[rec.start..rec.end].contains('\u{10400}')),
        "echoSecond MethodBodyOrigin must slice 4-byte non-BMP string literal cleanly"
    );
    for a in &first_spans {
        for b in &second_spans {
            assert!(
                a.end <= b.start,
                "echoFirst spans must precede echoSecond spans"
            );
        }
    }
}

#[test]
fn mapping_budget_truncation_keeps_committed_text_identical_and_reports_partial_gap() {
    let bytes = compile_single_class(
        "s57-map-budget-truncate",
        "MapBudgetHost.java",
        r#"
public class MapBudgetHost {
    int alpha;
    int beta;
    static int f1(int x) { return x + 1; }
    static int f2(int x) { return x + 2; }
    static int f3(int x) { return x + 3; }
}
"#,
        "MapBudgetHost.class",
    );
    let snapshot = open_snapshot(bytes);
    let source_map_req =
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    let full = recover_class_source(
        &snapshot,
        "MapBudgetHost",
        EnvironmentPolicy::SingleClass,
        &source_map_req,
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(full.execution, ExecutionReport::Complete { .. }));
    assert_eq!(full.class_map.state(), &ClassSourceMapState::Complete);
    assert_full_class_map_bound(&full);
    assert!(!full.class_map.metadata().is_empty());

    // Subtract 1 IrItem so all method bodies & committed class text finish identically, and only
    // the final optional ClassSourceMap materialization hits BudgetExceeded(IrItems).
    let mut tight_limits = task_limits(&[]).unwrap();
    tight_limits.ir_items = full.usage.ir_items - 1;
    let mut tight_budget = Budget::new(tight_limits);
    let truncated = recover_class_source(
        &snapshot,
        "MapBudgetHost",
        EnvironmentPolicy::SingleClass,
        &source_map_req,
        &mut tight_budget,
    );

    // Core text MUST NOT change by even one byte; zero new bodies decoded.
    assert_eq!(
        truncated.text.as_bytes(),
        full.text.as_bytes(),
        "mapping budget truncation must never alter committed class text"
    );
    assert_eq!(truncated.usage.method_bodies, full.usage.method_bodies);
    assert_full_class_map_bound(&truncated);

    // Map explicitly reports Partial + MappingBudgetTruncated gap + non-Complete execution.
    assert!(
        matches!(
            truncated.class_map.state(),
            ClassSourceMapState::Partial {
                reason,
                omitted_records,
            } if reason == "budget_exceeded_ir_items" && *omitted_records >= 1
        ),
        "expected Partial(budget_exceeded_ir_items), got {:?}",
        truncated.class_map.state()
    );
    assert!(
        truncated
            .class_map
            .gaps()
            .iter()
            .any(|gap| gap.kind == ClassSourceMapGapKind::MappingBudgetTruncated),
        "expected MappingBudgetTruncated gap, got {:?}",
        truncated.class_map.gaps()
    );
    assert!(
        matches!(
            truncated.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::IrItems,
                },
                ..
            }
        ),
        "mapping truncation must not claim Complete execution: {:?}",
        truncated.execution
    );
}

#[test]
fn partial_member_walk_records_explicit_class_source_map_gaps() {
    let bytes = compile_single_class(
        "s57-explicit-gaps",
        "GapHost.java",
        r#"
public class GapHost {
    static int a() { return 1; }
    static int b() { return 2; }
    static int c() { return 3; }
}
"#,
        "GapHost.class",
    );
    let snapshot = open_snapshot(bytes);
    let source_map_req =
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    let mut limits = task_limits(&[]).unwrap();
    limits.method_bodies = 1;
    let partial = recover_class_source(
        &snapshot,
        "GapHost",
        EnvironmentPolicy::SingleClass,
        &source_map_req,
        &mut Budget::new(limits),
    );
    assert_full_class_map_bound(&partial);
    assert!(
        matches!(
            partial.class_map.state(),
            ClassSourceMapState::Partial { .. }
        ),
        "stopped member walk must report Partial class_map state, got {:?}",
        partial.class_map.state()
    );
    assert!(
        partial.class_map.gaps().iter().any(|gap| matches!(
            gap.kind,
            ClassSourceMapGapKind::MethodNotProduced | ClassSourceMapGapKind::MemberTableTruncated
        )),
        "expected explicit gap for stopped/omitted methods, got {:?}",
        partial.class_map.gaps()
    );
}
