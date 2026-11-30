//! Class-level proof and staging channel for static and instance field initializers.
//!
//! Enforces JLS §12.4.2 / §12.5 field initialization order, S3 effect barriers, and atomic
//! all-or-nothing staging without mutating physical member ordering.

use std::collections::BTreeSet;

pub use crate::source_proof::{
    ClassSourceInitializerField, ClassSourceInitializerProof, InitializerProjectionFailure,
    prove_static_initializer_group, stage_instance_array_initializer_group,
    stage_static_initializer_group,
};

/// Derive the source-order field permutation from a proved static initializer group: proved fields
/// in their `<clinit>` write order followed by all remaining fields in physical order.
///
/// Returns `None` when the proof is not `Proved` or when a proved `field_index` does not resolve
/// uniquely against `field_indices`.
pub fn initializer_field_order_from_proof(
    proof: &ClassSourceInitializerProof,
    field_indices: &[u64],
) -> Option<Vec<usize>> {
    let ClassSourceInitializerProof::Proved { fields: proved } = proof else {
        return None;
    };
    let mut order = Vec::with_capacity(field_indices.len());
    let mut projected = BTreeSet::new();
    for entry in proved {
        let matching: Vec<usize> = field_indices
            .iter()
            .enumerate()
            .filter_map(|(pos, index)| (*index == entry.field_index).then_some(pos))
            .collect();
        let [physical] = matching.as_slice() else {
            return None;
        };
        let physical = *physical;
        if !projected.insert(physical) {
            return None;
        }
        order.push(physical);
    }
    for (physical, _) in field_indices.iter().enumerate() {
        if projected.insert(physical) {
            order.push(physical);
        }
    }
    (order.len() == field_indices.len()).then_some(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_order_places_proved_fields_in_write_order_then_remaining_physical() {
        let proof = ClassSourceInitializerProof::Proved {
            fields: vec![
                ClassSourceInitializerField {
                    field_index: 2,
                    write_order: 0,
                    write_bci: 4,
                },
                ClassSourceInitializerField {
                    field_index: 0,
                    write_order: 1,
                    write_bci: 9,
                },
            ],
        };
        assert_eq!(
            initializer_field_order_from_proof(&proof, &[0, 1, 2]),
            Some(vec![2, 0, 1])
        );
        assert_eq!(
            initializer_field_order_from_proof(&ClassSourceInitializerProof::NotApplicable, &[0]),
            None
        );
        assert_eq!(
            initializer_field_order_from_proof(&proof, &[0, 1]),
            None,
            "missing field index must reject the permutation"
        );
        let duplicate = ClassSourceInitializerProof::Proved {
            fields: vec![
                ClassSourceInitializerField {
                    field_index: 0,
                    write_order: 0,
                    write_bci: 4,
                },
                ClassSourceInitializerField {
                    field_index: 0,
                    write_order: 1,
                    write_bci: 9,
                },
            ],
        };
        assert_eq!(
            initializer_field_order_from_proof(&duplicate, &[0, 1]),
            None
        );
    }
}
