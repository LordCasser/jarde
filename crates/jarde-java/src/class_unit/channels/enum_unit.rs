//! Class-level proof channel for Java 8 enum constant groups, constructors, and `<clinit>` suffixes.

use std::sync::Arc;

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::MemberHeader;
use jarde_reader::error::Result;
use jarde_reader::model::{ExecutionReport, JvmString, PhysicalDefinitionId, PhysicalMethodId};

use crate::RecoveryReport;
use crate::class_unit::{EnumConstructorSignature, EnumConstructorSignatures};
use crate::report::{ClassEnumConstructorCandidates, ClassInitializerCandidates};

pub use crate::source_proof::{
    CTOR_DESCRIPTOR, DELEGATING_CTOR_DESCRIPTOR, EnumCodeInstruction, EnumCodeReference,
    EnumMethodCodeCandidate, EnumUserParameter, ProvedEnumConstant, ProvedEnumConstructorBody,
    ProvedEnumConstructorDelegationEdge, ProvedEnumMapSuffix, ProvedEnumStaticAssignment,
    ProvedEnumUserArgument, ProvedEnumUserConstructorTail, ProvedOrdinaryEnumConstantGroup,
    capture_method_code, may_capture_group_code,
};

use crate::source_proof::unique_method;

/// Read-only view of one published class-source field record consumed by the enum channel.
#[derive(Clone, Copy)]
pub struct EnumFieldView<'a> {
    pub index: u64,
    pub owner: &'a PhysicalDefinitionId,
    pub name: &'a JvmString,
    pub descriptor: &'a JvmString,
    pub access_flags: u16,
    pub declaration: Option<&'a str>,
    pub markers: &'a [String],
    pub annotations_clean: bool,
    pub type_annotations_clean: bool,
}

/// Read-only view of one published class-source method record consumed by the enum channel.
#[derive(Clone, Copy)]
pub struct EnumMethodView<'a> {
    pub index: u64,
    pub identity: &'a PhysicalMethodId,
    pub name: &'a JvmString,
    pub descriptor: &'a JvmString,
    pub access_flags: u16,
    pub has_declaration: bool,
    pub marker_count: usize,
    pub recovered: Option<(&'a RecoveryReport, &'a ExecutionReport)>,
}

/// Proved enum constant group: either ordinary constants or constants with anonymous class bodies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProvedEnumConstantGroup<M> {
    Ordinary(ProvedOrdinaryEnumConstantGroup),
    Body(ProvedEnumConstantBodyGroup<M>),
}

/// Proved enum constant-specific-body group parameterized over the caller's recovered member type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedEnumConstantBodyGroup<M> {
    pub constants: Vec<ProvedEnumBodyConstant<M>>,
    /// Source constructor recovered from the exact single-String assignment proof.
    pub constructor_text: Option<String>,
    /// The proved user tail of the shared source constructor, present exactly when the constant
    /// arguments came through the arbitrary grammar and the constructor stores each parameter
    /// into its own instance field.
    pub constructor_user_tail: Option<ProvedEnumUserConstructorTail>,
}

/// One constant entry inside a proved constant-specific-body enum group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedEnumBodyConstant<M> {
    pub field_index: u64,
    pub allocation_bci: u32,
    pub constructor_bci: u32,
    pub field_write_bci: u32,
    /// The proved user argument tail of this constant's constructor step, empty exactly when the
    /// constructor takes no user arguments.
    pub source_arguments: Vec<ProvedEnumUserArgument>,
    pub subclass: Option<PhysicalDefinitionId>,
    /// The selected child's already-recovered source-visible members. A direct constant has no
    /// child and no member sidecar; sharing this slice does not run recovery or copy reports.
    pub methods: Option<Arc<[M]>>,
}

/// Internal class-level enum proof verdict retained by class-source assembly until emission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClassSourceEnumConstantProof<M> {
    NotApplicable,
    Proved(ProvedEnumConstantGroup<M>),
    Refused { reason: String },
    Stopped { reason: String },
}

pub fn has_only_terminal_initializer_return(
    group: &ProvedOrdinaryEnumConstantGroup,
    code_candidates: &[EnumMethodCodeCandidate],
    initializer_candidates: &[ClassInitializerCandidates],
    constructor_signatures: &EnumConstructorSignatures,
    methods: &[EnumMethodView<'_>],
) -> bool {
    crate::source_proof::has_only_terminal_initializer_return(
        group,
        code_candidates,
        initializer_candidates,
        |index| {
            methods.get(index).map(|method| {
                constructor_signatures
                    .of(method.identity, method.index)
                    .source_tail()
            })
        },
        |index| methods.get(index).map(|method| method.identity),
    )
}

pub struct EnumStaticAssignmentInput<'a> {
    pub group: &'a ProvedOrdinaryEnumConstantGroup,
    pub owner: &'a [u8],
    pub field_headers: &'a [MemberHeader],
    pub source_fields: &'a [EnumFieldView<'a>],
    pub method_headers: &'a [MemberHeader],
    pub source_methods: &'a [EnumMethodView<'a>],
    pub code_candidates: &'a [EnumMethodCodeCandidate],
    pub initializer_candidates: &'a [ClassInitializerCandidates],
    pub budget: &'a mut Budget,
}

/// Supply the same-run facts for Java's own-static-int-call assignment proof.
/// Other suffix operations keep the original `<clinit>` and physical enum members.
pub fn prove_static_assignment_suffix(
    input: EnumStaticAssignmentInput<'_>,
) -> Result<Option<ProvedEnumStaticAssignment>> {
    let EnumStaticAssignmentInput {
        group,
        owner,
        field_headers,
        source_fields,
        method_headers,
        source_methods,
        code_candidates,
        initializer_candidates,
        budget,
    } = input;
    crate::source_proof::prove_static_assignment_suffix(
        group,
        owner,
        field_headers,
        method_headers,
        source_fields.len(),
        source_methods.len(),
        code_candidates,
        initializer_candidates,
        |index, header| {
            source_fields.get(index).map(|field| {
                (
                    field.owner,
                    field.index == u64::try_from(index).unwrap_or(u64::MAX)
                        && field.name.raw() == header.name.raw()
                        && field.descriptor.raw() == header.descriptor.raw()
                        && field.access_flags == header.access_flags,
                    field.declaration.is_some(),
                    field.markers.is_empty(),
                )
            })
        },
        |index| {
            source_methods.get(index).map(|method| {
                (
                    method.index,
                    method.identity,
                    method.has_declaration,
                    method.recovered,
                )
            })
        },
        budget,
    )
}

pub fn prove_map_initializer_suffix(
    input: EnumStaticAssignmentInput<'_>,
) -> Result<Option<ProvedEnumMapSuffix>> {
    let EnumStaticAssignmentInput {
        group,
        owner,
        field_headers,
        source_fields,
        method_headers,
        source_methods,
        code_candidates,
        initializer_candidates,
        budget,
    } = input;
    crate::source_proof::prove_map_initializer_suffix(
        group,
        owner,
        field_headers,
        method_headers,
        source_fields.len(),
        source_methods.len(),
        code_candidates,
        initializer_candidates,
        |index| {
            source_fields.get(index).map(|field| {
                (
                    field.index,
                    field.owner,
                    field.declaration,
                    field.markers,
                    field.annotations_clean,
                    field.type_annotations_clean,
                )
            })
        },
        |index| {
            source_methods.get(index).map(|method| {
                (
                    method.index,
                    method.identity,
                    method.has_declaration,
                    method.recovered,
                )
            })
        },
        budget,
    )
}

/// Class header facts needed by [`prove_group`].
#[derive(Clone, Copy)]
pub struct EnumClassDeclarationView<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub access_flags: u16,
    pub this_class: &'a [u8],
    pub super_class: Option<&'a [u8]>,
}

/// Prove the complete Java 8 ordinary enum pattern from one class read and its same-run
/// candidates. A refusal is a normal result; budget/cancellation errors remain errors so the
/// caller can publish them in the request's existing execution plane.
#[allow(clippy::too_many_arguments)]
pub fn prove_group<M>(
    declaration: EnumClassDeclarationView<'_>,
    class_version: (u16, u16),
    field_headers: &[MemberHeader],
    field_count: u64,
    fields_complete: bool,
    source_fields: &[EnumFieldView<'_>],
    method_headers: &[MemberHeader],
    method_count: u64,
    methods_complete: bool,
    source_methods: &[EnumMethodView<'_>],
    constructor_signatures: &EnumConstructorSignatures,
    code_candidates: &[EnumMethodCodeCandidate],
    initializer_candidates: &[ClassInitializerCandidates],
    constructor_candidates: &[ClassEnumConstructorCandidates],
    budget: &mut Budget,
) -> Result<ClassSourceEnumConstantProof<M>> {
    let result = crate::source_proof::prove_ordinary_enum_group(
        class_version,
        declaration.access_flags,
        declaration.this_class,
        declaration.super_class,
        field_headers,
        method_headers,
        initializer_candidates,
        constructor_candidates,
        |budget| {
            let refuse = |reason: &str| Err(reason.to_owned());
            if declaration.definition
                != source_fields
                    .first()
                    .map(|field| field.owner)
                    .unwrap_or(declaration.definition)
            {
                return Ok(refuse(
                    "the class-source declaration and physical member owner disagree",
                ));
            }

            if !fields_complete
                || !methods_complete
                || u64::try_from(field_headers.len()).unwrap_or(u64::MAX) != field_count
                || source_fields.len() != field_headers.len()
                || u64::try_from(method_headers.len()).unwrap_or(u64::MAX) != method_count
                || source_methods.len() != method_headers.len()
            {
                return Ok(refuse("the physical field or method table is incomplete"));
            }
            let work = u64::try_from(field_headers.len())
                .unwrap_or(u64::MAX)
                .saturating_add(u64::try_from(method_headers.len()).unwrap_or(u64::MAX));
            budget.charge(CountedBudgetDimension::IrItems, work)?;

            for (index, (header, source)) in field_headers.iter().zip(source_fields).enumerate() {
                if source.index != u64::try_from(index).unwrap_or(u64::MAX)
                    || source.name.raw() != header.name.raw()
                    || source.descriptor.raw() != header.descriptor.raw()
                    || source.access_flags != header.access_flags
                    || source.owner != declaration.definition
                {
                    return Ok(refuse(
                        "a published field does not match its physical table record",
                    ));
                }
            }
            for (index, (header, source)) in method_headers.iter().zip(source_methods).enumerate() {
                if source.index != u64::try_from(index).unwrap_or(u64::MAX)
                    || source.name.raw() != header.name.raw()
                    || source.descriptor.raw() != header.descriptor.raw()
                    || source.access_flags != header.access_flags
                    || &source.identity.owner != declaration.definition
                {
                    return Ok(refuse(
                        "a published method does not match its physical table record",
                    ));
                }
            }

            Ok(Ok(()))
        },
        |index| method_code(index, method_headers, source_methods, code_candidates),
        |index| {
            source_fields
                .get(index)
                .is_some_and(|source| source.declaration.is_some())
        },
        |index| {
            let source = &source_methods[index];
            let signature = constructor_signatures.of(source.identity, source.index);
            (
                signature.source_tail(),
                signature.erasure_refused(),
                source.marker_count,
            )
        },
        |index| source_methods[index].identity,
        |constants, backing_name, budget| {
            prove_constructor_delegation_edge(
                DelegationEdgeInput {
                    owner: declaration.this_class,
                    constants,
                    backing_name,
                    field_headers,
                    method_headers,
                    source_methods,
                    code_candidates,
                },
                budget,
            )
        },
        |method_index, budget| {
            prove_terminal_constructor_body(
                TerminalConstructorBodyInput {
                    owner: declaration.this_class,
                    method_index,
                    field_headers,
                    source_fields,
                    method_headers,
                    source_methods,
                    constructor_signatures,
                    code_candidates,
                    constructor_candidates,
                },
                budget,
            )
        },
        budget,
    )?;
    Ok(match result {
        Ok(None) => ClassSourceEnumConstantProof::NotApplicable,
        Ok(Some(group)) => {
            ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Ordinary(group))
        }
        Err(reason) => ClassSourceEnumConstantProof::Refused { reason },
    })
}

fn method_code<'a>(
    index: usize,
    headers: &[MemberHeader],
    source_methods: &[EnumMethodView<'_>],
    candidates: &'a [EnumMethodCodeCandidate],
) -> std::result::Result<&'a EnumMethodCodeCandidate, String> {
    let matching: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.table_index == u64::try_from(index).unwrap_or(u64::MAX))
        .collect();
    let [candidate] = matching.as_slice() else {
        return Err(format!(
            "the same-run Code sidecar for physical method table index {index} is absent or ambiguous"
        ));
    };
    let source = source_methods.get(index).ok_or_else(|| {
        format!("the class-source method record at physical table index {index} is absent")
    })?;
    let header = headers
        .get(index)
        .ok_or_else(|| format!("the method header at physical table index {index} is absent"))?;
    if candidate.member.as_ref() != Some(source.identity)
        || source.name.raw() != header.name.raw()
        || source.descriptor.raw() != header.descriptor.raw()
        || candidate.member.as_ref().is_none_or(|member| {
            member.name.0 != header.name.raw().0 || member.descriptor.0 != header.descriptor.raw().0
        })
    {
        return Err(format!(
            "the Code sidecar at physical method table index {index} names a different member"
        ));
    }
    Ok(candidate)
}

pub struct DelegationEdgeInput<'a> {
    pub owner: &'a [u8],
    pub constants: &'a [(usize, String, i32)],
    pub backing_name: &'a [u8],
    pub field_headers: &'a [MemberHeader],
    pub method_headers: &'a [MemberHeader],
    pub source_methods: &'a [EnumMethodView<'a>],
    pub code_candidates: &'a [EnumMethodCodeCandidate],
}

pub struct TerminalConstructorBodyInput<'a> {
    pub owner: &'a [u8],
    pub method_index: usize,
    pub field_headers: &'a [MemberHeader],
    pub source_fields: &'a [EnumFieldView<'a>],
    pub method_headers: &'a [MemberHeader],
    pub source_methods: &'a [EnumMethodView<'a>],
    pub constructor_signatures: &'a EnumConstructorSignatures,
    pub code_candidates: &'a [EnumMethodCodeCandidate],
    pub constructor_candidates: &'a [ClassEnumConstructorCandidates],
}

pub fn prove_constructor_delegation_edge(
    input: DelegationEdgeInput<'_>,
    budget: &mut Budget,
) -> Result<std::result::Result<ProvedEnumConstructorDelegationEdge, String>> {
    let DelegationEdgeInput {
        owner,
        constants,
        backing_name,
        field_headers,
        method_headers,
        source_methods,
        code_candidates,
    } = input;
    crate::source_proof::prove_constructor_delegation_edge(
        owner,
        constants,
        backing_name,
        field_headers,
        method_headers,
        code_candidates.len(),
        |index| method_code(index, method_headers, source_methods, code_candidates),
        budget,
    )
}

pub fn prove_terminal_constructor_body(
    input: TerminalConstructorBodyInput<'_>,
    budget: &mut Budget,
) -> Result<std::result::Result<ProvedEnumConstructorBody, String>> {
    let TerminalConstructorBodyInput {
        owner,
        method_index,
        field_headers,
        source_fields,
        method_headers,
        source_methods,
        constructor_signatures,
        code_candidates,
        constructor_candidates,
    } = input;
    let refuse = |reason: &str| Ok(Err(reason.to_owned()));
    budget.charge(
        CountedBudgetDimension::IrItems,
        u64::try_from(field_headers.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(method_headers.len()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(code_candidates.len()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(constructor_candidates.len()).unwrap_or(u64::MAX)),
    )?;
    budget.poll()?;

    let Some(header) = method_headers.get(method_index) else {
        return refuse("the edge's terminal method index is outside the physical method table");
    };
    let Some(source) = source_methods.get(method_index) else {
        return refuse("the terminal constructor has no class-source member record");
    };
    let Ok(method_index_u64) = u64::try_from(method_index) else {
        return refuse("the terminal constructor index does not fit its physical identity");
    };
    let signature = constructor_signatures.of(source.identity, source.index);
    if source.index != method_index_u64
        || source.name.raw().0 != b"<init>"
        || source.descriptor.raw().0 != CTOR_DESCRIPTOR
        || header.name.raw().0 != b"<init>"
        || header.descriptor.raw().0 != CTOR_DESCRIPTOR
        || !crate::source_proof::terminal_enum_constructor_source_applicable(
            header,
            signature.source_tail(),
            signature.erasure_refused(),
            source.marker_count,
            source.recovered,
        )
    {
        return refuse(
            "the terminal constructor identity, source Signature, refusal marker, or body outcome is not exact",
        );
    }
    let delegating_index =
        match unique_method(method_headers, b"<init>", DELEGATING_CTOR_DESCRIPTOR) {
            Ok(index) => index,
            Err(reason) => return refuse(&reason),
        };
    let Some(delegating_header) = method_headers.get(delegating_index) else {
        return refuse("the no-source-argument constructor is absent from the physical table");
    };
    let Some(delegating_source) = source_methods.get(delegating_index) else {
        return refuse("the no-source-argument constructor has no class-source record");
    };
    if !enum_constructor_signature_matches(
        delegating_header,
        delegating_source,
        constructor_signatures.of(delegating_source.identity, delegating_source.index),
        DELEGATING_CTOR_DESCRIPTOR,
    ) {
        return refuse("the no-source-argument constructor does not have the exact ()V Signature");
    }

    let matching_code: Vec<_> = code_candidates
        .iter()
        .filter(|candidate| candidate.table_index == method_index_u64)
        .collect();
    let [code] = matching_code.as_slice() else {
        return refuse("the terminal constructor Code candidate is absent or ambiguous");
    };
    if code.member.as_ref() != Some(source.identity) {
        return refuse("the terminal constructor Code stream is partial, handled, or not exact");
    }
    crate::source_proof::prove_terminal_constructor_body(
        owner,
        method_index,
        field_headers,
        code,
        constructor_candidates,
        source.identity,
        |index, name| {
            source_fields.get(index).map(|source| {
                (
                    source.index == u64::try_from(index).unwrap_or(u64::MAX)
                        && source.name.raw().0 == name
                        && source.descriptor.raw().0 == b"I",
                    source.declaration.is_some(),
                    source.markers.is_empty(),
                    source.annotations_clean,
                    source.type_annotations_clean,
                )
            })
        },
        budget,
    )
}

fn enum_constructor_signature_matches(
    header: &MemberHeader,
    source: &EnumMethodView<'_>,
    signature: EnumConstructorSignature,
    physical_descriptor: &[u8],
) -> bool {
    crate::source_proof::enum_constructor_signature_matches(
        header,
        signature.source_tail(),
        signature.erasure_refused(),
        source.marker_count,
        physical_descriptor,
    )
}

#[cfg(test)]
mod tests {
    use crate::source_proof::{
        array_descriptor, object_descriptor, value_of_descriptor, values_descriptor,
    };

    #[test]
    fn object_and_array_descriptors_follow_the_classfile_owner() {
        assert_eq!(object_descriptor(b"p/Stage"), b"Lp/Stage;");
        assert_eq!(array_descriptor(b"p/Stage"), b"[Lp/Stage;");
        assert_eq!(values_descriptor(b"p/Stage"), b"()[Lp/Stage;");
        assert_eq!(
            value_of_descriptor(b"p/Stage"),
            b"(Ljava/lang/String;)Lp/Stage;"
        );
    }
}
