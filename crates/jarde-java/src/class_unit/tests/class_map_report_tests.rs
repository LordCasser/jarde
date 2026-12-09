use super::*;
use jarde_reader::model::{
    ClassBytesId, Digest, PhysicalClassLocation, PhysicalVariant, SnapshotId,
};
use jarde_reader::view::{LayoutMode, MultiReleasePolicy, PhysicalScope, RuntimeProfile};

fn report(text: &str, class_map: ClassSourceMap) -> ClassSourceReport {
    ClassSourceReport {
        source_target: crate::SourceTarget::JAVA_8,
        runtime_profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        view: PhysicalView {
            snapshot: SnapshotId("class-map".to_owned()),
            scope: PhysicalScope::SnapshotAll,
        },
        class: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId("class-map".to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest("class-map".to_owned()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        },
        declaration: None,
        stages: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        integer_constant_projections: Vec::new(),
        direct_override_proofs: Vec::new(),
        member_family: ClassSourceMemberFamily::Absent,
        nested_enum_family: ClassSourceNestedEnumFamily::Absent,
        nested_annotation_family: ClassSourceNestedAnnotationFamily::Absent,
        anonymous_interface_projection: ClassSourceAnonymousInterfaceProjection::Absent,
        bridge_proofs: Vec::new(),
        enum_switch_proofs: Vec::new(),
        initializer_proof: ClassSourceInitializerProof::NotApplicable,
        projection_inputs: ClassSourceProjectionInputs::default(),
        text: text.to_owned(),
        class_map,
        limits: Limits::default(),
        usage: UsageSnapshot::default(),
        coverage: Coverage::not_requested(),
        execution: ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        },
        diagnostics: Vec::new(),
    }
}

#[test]
fn class_map_slices_non_bmp_text_and_clears_when_rebinding_fails() {
    let text = "a𠀀b";
    let scalar = text.find('𠀀').expect("non-BMP scalar");
    let map = ClassSourceMap::bind(
        text,
        vec![MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MemberMethodDeclaration,
            start: scalar,
            end: scalar + '𠀀'.len_utf8(),
            anchors: Vec::new(),
        }],
    )
    .expect("the scalar is one UTF-8 span");
    let mut report = report(text, map);
    let record = &report.class_map.records()[0];
    assert_eq!(report.text.get(record.start..record.end), Some("𠀀"));
    let stale = report.class_map.records().to_vec();
    let shorter = "ab";
    assert!(ClassSourceMap::bind(shorter, stale).is_none());
    report.text = shorter.to_owned();
    report.class_map = ClassSourceMap::default();
    assert!(report.class_map.records().is_empty());
    let json = serde_json::to_value(&report).expect("report serializes");
    assert!(json.get("class_map").is_none());
    assert!(json.get("text").is_some());
}

#[test]
fn apply_ergonomic_style_rebinds_class_map_and_clears_all_five_derived_offset_channels() {
    let canonical = "// jarde: presentation of `p/Host` from the class file's own declaration\n\
                     package p;\n\n\
                     public class Host extends java.lang.Object {\n\
                         public static void m() {\n\
                             java.io.PrintStream out = java.lang.System.out;\n\
                             out.println(0x1.91eb851eb851fp1d);\n\
                             return;\n\
                         }\n\
                     }\n";
    let dummy_span = || MemberFamilyDerivedProjection {
        kind: MemberFamilyDerivedKind::IntegerConstantName,
        start: 0,
        end: 2,
        anchors: Vec::new(),
    };
    let mut rep = report(
        canonical,
        ClassSourceMap::bind_full(
            canonical,
            crate::ClassSourceMapState::Complete,
            vec![dummy_span()],
            Vec::new(),
            Vec::new(),
        )
        .expect("binds canonical"),
    );
    let relation = ClassSourceMemberRelation {
        root: rep.class.clone(),
        child: rep.class.clone(),
        simple_name: "Child".to_owned(),
        access_flags: 0x0009,
    };
    let child_report = Box::new(report("public class Child {}", ClassSourceMap::default()));
    rep.integer_constant_projections = vec![dummy_span()];
    rep.member_family = ClassSourceMemberFamily::PreparedFold {
        members: Vec::new(),
        projection: ClassSourceMemberProjection::Projected {
            derived: vec![dummy_span()],
        },
    };
    rep.nested_enum_family = ClassSourceNestedEnumFamily::Prepared {
        relation: Box::new(relation.clone()),
        child: child_report.clone(),
        projection: ClassSourceNestedEnumProjection::Projected {
            derived: vec![dummy_span()],
        },
    };
    rep.nested_annotation_family = ClassSourceNestedAnnotationFamily::Prepared {
        relation: Box::new(relation),
        child: child_report,
        projection: ClassSourceNestedAnnotationProjection::Projected {
            derived: vec![dummy_span()],
        },
    };
    rep.anonymous_interface_projection = ClassSourceAnonymousInterfaceProjection::Projected {
        derived: vec![dummy_span()],
    };

    let same_pkg = std::collections::BTreeSet::from(["Host".to_owned()]);
    rep.apply_ergonomic_style(Some(&same_pkg));

    assert!(
        rep.text.contains("import java.io.PrintStream;"),
        "{}",
        rep.text
    );
    assert!(
        !rep.text.contains("extends java.lang.Object"),
        "{}",
        rep.text
    );
    assert!(rep.text.contains("out.println(3.14);"), "{}", rep.text);
    assert!(!rep.text.contains("return;"), "{}", rep.text);
    assert_eq!(
        rep.class_map.state(),
        &crate::ClassSourceMapState::NotRequested
    );
    assert!(rep.class_map.records().is_empty());
    assert!(rep.class_map.metadata().is_empty());
    assert!(rep.class_map.gaps().is_empty());
    assert_eq!(
        rep.class_map.digest(),
        *blake3::hash(rep.text.as_bytes()).as_bytes()
    );
    assert!(rep.integer_constant_projections.is_empty());
    assert!(matches!(
        &rep.member_family,
        ClassSourceMemberFamily::PreparedFold {
            projection: ClassSourceMemberProjection::Projected { derived },
            ..
        } if derived.is_empty()
    ));
    assert!(matches!(
        &rep.nested_enum_family,
        ClassSourceNestedEnumFamily::Prepared {
            projection: ClassSourceNestedEnumProjection::Projected { derived },
            ..
        } if derived.is_empty()
    ));
    assert!(matches!(
        &rep.nested_annotation_family,
        ClassSourceNestedAnnotationFamily::Prepared {
            projection: ClassSourceNestedAnnotationProjection::Projected { derived },
            ..
        } if derived.is_empty()
    ));
    assert!(matches!(
        &rep.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Projected { derived } if derived.is_empty()
    ));
}
