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
