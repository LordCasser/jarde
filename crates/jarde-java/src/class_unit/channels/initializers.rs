//! Class-level proof and staging channel for static and instance field initializers.
//!
//! Enforces JLS §12.4.2 / §12.5 field initialization order, S3 effect barriers, and atomic
//! all-or-nothing staging without mutating physical member ordering.

use std::collections::BTreeSet;

use jarde_reader::artifact::budget_dimension_code;
use jarde_reader::budget::Budget;
use jarde_reader::classfile::MemberHeader;
use jarde_reader::error::Result;
use jarde_reader::model::{
    Diagnostic, DiagnosticSeverity, ExecutionReport, PhysicalMethodId, Provenance,
    TerminationReason,
};

use crate::class_unit::source_model::{
    ClassSourceDeclaration, ClassSourceField, ClassSourceMethod, ClassSourceOutcome,
};
use crate::names::SourceClassNames;
use crate::report::{
    AnonymousAllocationScan, ClassInitializerCandidates, ClassSourceMethodAst,
    GenericConstructorCandidate,
};
pub use crate::source_proof::{
    ClassSourceInitializerField, ClassSourceInitializerProof, InitializerProjectionFailure,
    prove_static_initializer_group, stage_instance_array_initializer_group,
    stage_static_initializer_group,
};
use crate::stop::StopReason;

/// Borrowed inputs for proving a class's static initializer field group.
pub struct StaticInitializerGroupInput<'a> {
    pub declaration: &'a ClassSourceDeclaration,
    pub field_headers: &'a [MemberHeader],
    pub field_count: u64,
    pub fields_complete: bool,
    pub source_fields: &'a [ClassSourceField],
    pub constant_value_spellable: &'a [bool],
    pub method_headers: &'a [MemberHeader],
    pub method_count: u64,
    pub methods_complete: bool,
    pub source_methods: &'a [ClassSourceMethod],
    pub initializer_candidates: &'a [ClassInitializerCandidates],
}

/// Supply the selected same-run facts to Java's complete static-initializer policy.
pub fn prove_class_source_static_initializer_group(
    input: StaticInitializerGroupInput<'_>,
    budget: &mut Budget,
) -> Result<ClassSourceInitializerProof> {
    let StaticInitializerGroupInput {
        declaration,
        field_headers,
        field_count,
        fields_complete,
        source_fields,
        constant_value_spellable,
        method_headers,
        method_count,
        methods_complete,
        source_methods,
        initializer_candidates,
    } = input;
    prove_static_initializer_group(
        (
            declaration.item.declaration.access_flags,
            &declaration.item.declaration.this_class,
        ),
        field_headers,
        field_count,
        fields_complete,
        source_fields,
        constant_value_spellable,
        method_headers,
        method_count,
        methods_complete,
        source_methods,
        initializer_candidates,
        |field| {
            (
                field.item.index,
                &field.item.name,
                &field.item.descriptor,
                field.item.access_flags,
                field.declaration.is_some(),
            )
        },
        |method| {
            (
                &method.item.identity,
                match &method.outcome {
                    ClassSourceOutcome::Recovered { report, analysis } => {
                        Some((report.as_ref(), &analysis.execution))
                    }
                    _ => None,
                },
            )
        },
        budget,
    )
}

/// Retained per-method AST bundle used when proving common instance array initializers.
pub type InstanceArrayMethodAst = (
    PhysicalMethodId,
    ClassSourceMethodAst,
    Option<GenericConstructorCandidate>,
    Option<AnonymousAllocationScan>,
);

/// Borrowed read-only inputs for staging common instance array field initializers.
pub struct InstanceArrayInitializerInput<'a> {
    pub declaration: &'a ClassSourceDeclaration,
    pub headers: &'a [MemberHeader],
    pub methods: &'a [ClassSourceMethod],
    pub asts: &'a [InstanceArrayMethodAst],
    pub field_headers: &'a [MemberHeader],
    pub field_order: Option<&'a [usize]>,
    pub already_staged_members: &'a [u64],
}

/// Stage and atomically apply the common instance array field initializer projection.
pub fn project_instance_array_initializer_group(
    input: InstanceArrayInitializerInput<'_>,
    fields: &mut [ClassSourceField],
    member_texts: &mut Vec<(u64, String)>,
    budget: &mut Budget,
) -> std::result::Result<(), InitializerProjectionFailure> {
    let InstanceArrayInitializerInput {
        declaration,
        headers,
        methods,
        asts,
        field_headers,
        field_order,
        already_staged_members,
    } = input;
    let Some((staged_fields, staged_methods)) = stage_instance_array_initializer_group(
        declaration.item.declaration.access_flags,
        &declaration.item.declaration.this_class.raw().0,
        headers,
        fields,
        methods,
        asts,
        field_headers,
        field_order,
        member_texts,
        already_staged_members,
        |field| {
            (
                &field.item.name.raw().0,
                &field.item.descriptor.raw().0,
                field.item.access_flags,
                field.declaration.as_deref(),
            )
        },
        |method| {
            (
                method.item.index,
                &method.item.identity,
                match &method.outcome {
                    ClassSourceOutcome::Recovered { report, analysis } => {
                        Some((report.as_ref(), &analysis.execution))
                    }
                    _ => None,
                },
            )
        },
        |candidate| (&candidate.0, &candidate.1),
        |method| {
            (
                method.declaration.as_deref(),
                method.text.as_str(),
                method.markers.as_slice(),
                &method.annotations,
                &method.item.name,
                &method.item.descriptor,
            )
        },
        budget,
    )?
    else {
        return Ok(());
    };
    // Java has validated and paid for the entire group, including the final pre-commit poll.
    for (index, declaration) in staged_fields {
        fields[index].declaration = Some(declaration);
    }
    member_texts.extend(staged_methods);
    Ok(())
}

/// Commit only after Java has staged and checked every RHS and the complete source order.
pub fn project_static_initializer_group(
    proof: &ClassSourceInitializerProof,
    source_names: SourceClassNames<'_>,
    fields: &mut [ClassSourceField],
    methods: &[ClassSourceMethod],
    candidate_runs: &[ClassInitializerCandidates],
    budget: &mut Budget,
) -> std::result::Result<Option<Vec<usize>>, InitializerProjectionFailure> {
    let Some((field_order, staged_initializers)) = stage_static_initializer_group(
        proof,
        source_names,
        fields,
        methods,
        candidate_runs,
        |field| (field.item.index, field.declaration.is_some()),
        |method| &method.item.identity,
        budget,
    )?
    else {
        return Ok(None);
    };
    // The plan is complete and every output byte was paid for; only now publish any initializer.
    for (physical_index, fragment) in staged_initializers {
        fields[physical_index]
            .declaration
            .as_mut()
            .expect("the staged declaration was checked")
            .push_str(&fragment);
    }
    Ok(Some(field_order))
}

/// Maps an expression formatter stop into the class-source request's execution and diagnostic
/// planes. The original proof remains available, while the absence of a source order keeps the
/// untouched `<clinit>` presentation in place.
pub fn initializer_projection_stop(
    stop: &StopReason,
    budget: &Budget,
    provenance: Option<Provenance>,
) -> (ExecutionReport, Diagnostic) {
    let usage = budget.usage();
    let (execution, code, severity, message) = match stop {
        StopReason::Budget {
            dimension,
            written,
            limit,
            at,
            ..
        } => {
            let dimension = *dimension;
            (
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded { dimension },
                    usage,
                },
                format!("budget_exceeded_{}", budget_dimension_code(dimension)),
                DiagnosticSeverity::Error,
                format!(
                    "initializer projection stopped on {dimension:?} after {written} byte(s) of {limit}, at {}",
                    at.map_or("no node".to_owned(), |bci| format!("BCI {bci}"))
                ),
            )
        }
        StopReason::Cancelled { at } => (
            ExecutionReport::Cancelled { usage },
            "jre_cancelled".to_owned(),
            DiagnosticSeverity::Warning,
            format!(
                "initializer projection was cancelled{}",
                at.map_or(String::new(), |bci| format!(" at BCI {bci}"))
            ),
        ),
        StopReason::Interrupted { code, at } => (
            ExecutionReport::Partial {
                reason: TerminationReason::Error {
                    code: (*code).to_owned(),
                },
                usage,
            },
            (*code).to_owned(),
            DiagnosticSeverity::Error,
            format!(
                "initializer projection stopped ({code}){}",
                at.map_or(String::new(), |bci| format!(" at BCI {bci}"))
            ),
        ),
        StopReason::EvidenceRefused { code, at, message } => (
            ExecutionReport::Partial {
                reason: TerminationReason::Unsupported {
                    code: (*code).to_owned(),
                },
                usage,
            },
            (*code).to_owned(),
            DiagnosticSeverity::Error,
            format!(
                "initializer projection was refused: {message}{}",
                at.map_or(String::new(), |bci| format!(" at BCI {bci}"))
            ),
        ),
        StopReason::IrTableMissing { table } => (
            ExecutionReport::Partial {
                reason: TerminationReason::Unsupported {
                    code: "jre_ir_table_missing".to_owned(),
                },
                usage,
            },
            "jre_ir_table_missing".to_owned(),
            DiagnosticSeverity::Error,
            format!(
                "initializer projection has no {table} table, so its expression cannot be emitted"
            ),
        ),
    };
    (
        execution,
        Diagnostic {
            code,
            severity,
            message,
            provenance,
        },
    )
}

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
