use super::{enum_int_static_field_owner_refusal, enum_owner_has_type_name_shadow};

#[test]
fn static_field_owner_gate_rejects_self_cross_package_and_binary_member_names() {
    assert!(enum_int_static_field_owner_refusal(b"demo/Enum", b"demo/Enum", b"I").is_some());
    assert!(enum_int_static_field_owner_refusal(b"demo/Enum", b"other/Ints", b"I").is_some());
    assert!(enum_int_static_field_owner_refusal(b"demo/Enum", b"demo/Outer$Ints", b"I").is_some());
    assert!(enum_int_static_field_owner_refusal(b"demo/Enum", b"demo/Ints", b"B").is_some());
    assert_eq!(
        enum_int_static_field_owner_refusal(b"demo/Enum", b"demo/Ints", b"I"),
        None
    );
}

#[test]
fn same_enum_owner_is_rejected_before_any_dependency_read() {
    assert!(enum_int_static_field_owner_refusal(b"demo/Enum", b"demo/Enum", b"I").is_some());
}

#[test]
fn same_package_owner_name_is_rejected_when_an_enum_member_shadows_it() {
    let rows = [jarde_reader::classfile::InnerClassFacts {
        class_index: 1,
        outer_class_index: 2,
        inner_name: Some(jarde_reader::model::JvmBytes(b"Ints".to_vec())),
        access_flags: 0x0009,
    }];
    assert!(enum_owner_has_type_name_shadow(b"E", b"Ints", &rows));
    assert!(enum_owner_has_type_name_shadow(
        b"demo/E",
        b"demo/Ints",
        &rows
    ));
    assert!(!enum_owner_has_type_name_shadow(
        b"demo/E",
        b"other/Ints",
        &rows
    ));
    assert!(!enum_owner_has_type_name_shadow(b"E", b"demo/Ints", &rows));
}
