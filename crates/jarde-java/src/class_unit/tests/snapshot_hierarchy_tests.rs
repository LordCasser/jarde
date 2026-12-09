use jarde_reader::budget::{Budget, Limits};
use jarde_reader::view::LoaderId;

use crate::source_proof::{
    named_reference_class, reference_parameter_sites_checked, snapshot_aastore_reference_pair,
    snapshot_reference_descriptor_shape, snapshot_reference_shape,
};

fn sites(descriptor: &[u8], receiver_slots: usize) -> Option<Vec<(usize, Vec<u8>)>> {
    let mut budget = Budget::new(Limits {
        analysis_steps: u64::MAX,
        ir_items: u64::MAX,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    });
    reference_parameter_sites_checked(descriptor, receiver_slots, &mut budget)
        .ok()
        .flatten()
        .map(|sites| {
            sites
                .into_iter()
                .map(|(ordinal, name)| (ordinal, name.to_vec()))
                .collect()
        })
}

#[test]
fn parameter_ordinals_count_values_not_slots() {
    assert_eq!(
        sites(b"(Ljava/lang/String;JLH1$Greet;[Ljava/lang/Object;)V", 0),
        Some(vec![
            (0, b"java/lang/String".to_vec()),
            (2, b"H1$Greet".to_vec()),
            (3, b"[Ljava/lang/Object;".to_vec())
        ])
    );
    assert_eq!(
        sites(b"(LH1$Greet;Ljava/lang/String;)Ljava/lang/String;", 1),
        Some(vec![
            (1, b"H1$Greet".to_vec()),
            (2, b"java/lang/String".to_vec())
        ])
    );
    assert_eq!(sites(b"(LH1$Greet", 0), None);
}

#[test]
fn named_reference_classes_carry_both_spellings_and_no_arrays() {
    let named = |name: &[u8]| {
        jarde_jvm::method_ir::Value::Ref(jarde_jvm::method_ir::RefType::Named {
            name: name.to_vec(),
            loader: Box::new(LoaderId("app".to_owned())),
        })
    };
    assert_eq!(
        named_reference_class(&named(b"LH1$TwoLevel;")),
        Some(&b"H1$TwoLevel"[..])
    );
    assert_eq!(
        named_reference_class(&named(b"H1$TwoLevel")),
        Some(&b"H1$TwoLevel"[..])
    );
    assert_eq!(named_reference_class(&named(b"[LH1$Greet;")), None);
    assert_eq!(
        named_reference_class(&jarde_jvm::method_ir::Value::Ref(
            jarde_jvm::method_ir::RefType::Unknown
        )),
        None
    );
}

#[test]
fn snapshot_reference_shapes_preserve_class_array_rank_and_reject_primitives() {
    let scalar = snapshot_reference_shape(b"Lpkg/Child;").expect("named class");
    assert_eq!(scalar.source_type, "pkg.Child");
    assert_eq!(scalar.leaf_class.as_slice(), b"pkg/Child");
    assert_eq!(scalar.rank, 0);

    assert_eq!(
        snapshot_reference_shape(b"I")
            .expect("source-side internal class name")
            .source_type,
        "I"
    );

    let array = snapshot_reference_shape(b"[[Lpkg/Child;").expect("rank-two class array");
    assert_eq!(array.source_type, "pkg.Child[][]");
    assert_eq!(array.leaf_class.as_slice(), b"pkg/Child");
    assert_eq!(array.rank, 2);

    assert!(snapshot_reference_shape(b"[[I").is_none());
    assert!(snapshot_reference_shape(b"[Lpkg/Child").is_none());
    assert!(snapshot_reference_descriptor_shape(b"I").is_none());
    assert!(snapshot_reference_descriptor_shape(b"[I").is_none());
    assert!(snapshot_reference_descriptor_shape(b"[[I").is_none());
    assert!(snapshot_reference_descriptor_shape(b"[Lpkg/Child").is_none());
}

#[test]
fn snapshot_aastore_pair_requires_reference_array_index_and_matching_loader() {
    use jarde_jvm::method_ir::{RefType, Value};

    let app_loader = LoaderId("app".to_owned());
    let named = |name: &[u8]| {
        Value::Ref(RefType::Named {
            name: name.to_vec(),
            loader: Box::new(app_loader.clone()),
        })
    };
    let pair = snapshot_aastore_reference_pair(
        &named(b"[Lpkg/Base;"),
        &Value::Int,
        &named(b"pkg/Child"),
        &app_loader,
    )
    .expect("one-dimensional reference store");
    assert_eq!(pair.0.source_type, "pkg.Child");
    assert_eq!(pair.1.source_type, "pkg.Base");

    assert!(
        snapshot_aastore_reference_pair(
            &named(b"[I"),
            &Value::Int,
            &named(b"pkg/Child"),
            &app_loader,
        )
        .is_none()
    );
    assert!(
        snapshot_aastore_reference_pair(&named(b"[[I"), &Value::Int, &named(b"[I"), &app_loader)
            .is_none()
    );
    assert!(
        snapshot_aastore_reference_pair(
            &named(b"[Lpkg/Base;"),
            &Value::Long,
            &named(b"pkg/Child"),
            &app_loader,
        )
        .is_none()
    );
    assert!(
        snapshot_aastore_reference_pair(
            &named(b"[Lpkg/Base"),
            &Value::Int,
            &named(b"pkg/Child"),
            &app_loader,
        )
        .is_none()
    );

    let other_loader = Value::Ref(RefType::Named {
        name: b"pkg/Child".to_vec(),
        loader: Box::new(LoaderId("other".to_owned())),
    });
    assert!(
        snapshot_aastore_reference_pair(
            &named(b"[Lpkg/Base;"),
            &Value::Int,
            &other_loader,
            &app_loader,
        )
        .is_none()
    );

    let wrong_selected_loader = LoaderId("selected-elsewhere".to_owned());
    assert!(
        snapshot_aastore_reference_pair(
            &named(b"[Lpkg/Base;"),
            &Value::Int,
            &named(b"pkg/Child"),
            &wrong_selected_loader,
        )
        .is_none()
    );
}
