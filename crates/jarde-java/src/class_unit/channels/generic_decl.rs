//! Class-unit generic declaration and declared-value-type proof channel (D14.6).

use jarde_jvm::method_ir::MethodIr;
use jarde_jvm::resolver::ResolvedMemberRef;
use jarde_reader::budget::Budget;
use jarde_reader::error::Result;
use jarde_reader::model::JvmString;
use jarde_reader::view::LoaderId;

use crate::generic_types;
use crate::report::{DeclaredGenericTypes, DeclaredTypesCause};
use crate::source_proof::{DependencyResult, RecoveryHeaders, ReferenceClassHeader};

pub mod call_components;
pub mod declared_bodies;

pub use call_components::{
    GenericCallClassContext, GenericCallInventoryFaultAction, GenericCallMemberInputs,
    GenericCallMethodAst, GenericCallMutState, GenericCallProjectionInput, descriptor_arity,
    generic_call_signature_needs_transaction_from_member, project_generic_call_components,
};
pub use declared_bodies::{
    DeclaredBodiesCandidates, DeclaredBodiesClassInput, DeclaredBodiesMutState,
    DeclaredBodyStagedEmission, DeclaredClassTypesInput, DeclaredMethodCandidate,
    GenericPlanCommitter, HeaderInterfaceQuery, StagedClassHeaderCandidate, StagedDeclaredField,
    StagedDeclaredMethod, attach_same_class_field_receivers, project_declared_method_bodies,
    prove_direct_generic_superclass_parent, prove_header_interface_definition,
    same_class_published_method_parameters, stage_declared_class_types,
};

/// Bound class-level declared-generic context for one class source request.
///
/// Encapsulates the internal `generic_types` arena so external callers cannot inspect or
/// construct unproved declared-type nodes directly.
pub struct DeclaredClassGenericContext {
    types: DeclaredGenericTypes,
    superclass: usize,
    interfaces: Vec<usize>,
}

/// One field bound in [`DeclaredClassGenericContext`] whose declared type proved admissible.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedDeclaredFieldType {
    pub index: usize,
    pub spelling: String,
    pub uses_class_header: bool,
}

impl DeclaredClassGenericContext {
    /// Open and bind the class-level declared-generic context for `actual_class`.
    pub fn open<H: RecoveryHeaders>(
        actual_class: &ResolvedMemberRef,
        header: &ReferenceClassHeader,
        headers: &mut H,
        budget: &mut Budget,
    ) -> std::result::Result<DependencyResult<Self>, H::Error> {
        match generic_types::declared_class_types(actual_class, header, headers, budget)? {
            DependencyResult::Found((types, superclass, interfaces)) => {
                Ok(DependencyResult::Found(Self {
                    types,
                    superclass,
                    interfaces,
                }))
            }
            DependencyResult::Missing => Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => Ok(DependencyResult::Unknown),
        }
    }

    /// Spell the declared generic class header and optional type parameter clause.
    #[allow(clippy::too_many_arguments)]
    pub fn spell_class_declaration(
        &self,
        name: &str,
        this_class: &JvmString,
        flags: u16,
        physical_super: &JvmString,
        physical_interfaces: &[JvmString],
        budget: &mut Budget,
    ) -> Result<Option<(String, Option<String>)>> {
        generic_types::declared_class_declaration(
            &self.types,
            self.superclass,
            &self.interfaces,
            name,
            this_class,
            flags,
            physical_super,
            physical_interfaces,
            budget,
        )
    }

    /// Bind eligible fields, prove declared relations once across the class arena, and spell each
    /// admissible field type together with whether it references the class's generic header.
    pub fn bind_and_prove_fields<H: RecoveryHeaders>(
        &mut self,
        header: &ReferenceClassHeader,
        eligible_field_indices: &[usize],
        headers: &mut H,
        budget: &mut Budget,
    ) -> std::result::Result<Vec<ProvedDeclaredFieldType>, H::Error> {
        let mut nodes = Vec::new();
        for &index in eligible_field_indices {
            budget.poll()?;
            if let DependencyResult::Found(node) = generic_types::bind_declared_field_type(
                &mut self.types,
                header,
                index,
                headers,
                budget,
            )? {
                budget.charge(jarde_reader::budget::CountedBudgetDimension::IrItems, 1)?;
                nodes.push((index, node));
            }
        }
        generic_types::prove_declared_relations(&mut self.types, headers, budget)?;
        let mut proved = Vec::new();
        for (index, node) in nodes {
            if !self.types.admissible.contains(&node) {
                continue;
            }
            let uses_class_header =
                generic_types::declared_type_uses_class_header(&self.types, node, budget)?;
            let Some(spelling) = generic_types::spell_declared_type(&self.types, node, budget)?
            else {
                continue;
            };
            proved.push(ProvedDeclaredFieldType {
                index,
                spelling,
                uses_class_header,
            });
        }
        Ok(proved)
    }
}

/// Indices of fields whose declared `Signature` references class-scope type variables.
pub fn class_scope_field_dependencies(
    header: &ReferenceClassHeader,
    budget: &mut Budget,
) -> Result<Option<Vec<usize>>> {
    generic_types::class_scope_field_dependencies(header, budget)
}

/// Spell a declared generic method header from an already-proved method [`DeclaredGenericTypes`].
pub(crate) fn spell_declared_method_declaration(
    types: &DeclaredGenericTypes,
    formal_names: &[(u16, String)],
    raw_name: &[u8],
    access_flags: u16,
    physical_throws: &[String],
    budget: &mut Budget,
) -> Result<Option<String>> {
    generic_types::declared_method_declaration(
        types,
        formal_names,
        raw_name,
        access_flags,
        physical_throws,
        budget,
    )
}

/// Non-mutating lookup of already-known generic headers for fast-path suppression of optional
/// declared-value-type proofs.
pub trait KnownGenericHeaders {
    fn known_generic(&self, loader: &LoaderId, owner: &[u8]) -> Option<&ReferenceClassHeader>;
}

/// Prove method-level declared value types when needed for `ir`, enforcing standalone vs
/// class-collector publication rules and honest `DeclaredTypesCause` attribution.
pub(crate) fn prove_method_declared_value_types<H: RecoveryHeaders + KnownGenericHeaders>(
    ir: &MethodIr,
    loader: &LoaderId,
    headers: &mut H,
    class_collector: bool,
    budget: &mut Budget,
) -> std::result::Result<(Option<DeclaredGenericTypes>, Option<DeclaredTypesCause>), H::Error> {
    let needs_declared = generic_types::needs_declared_value_types(
        ir,
        |owner| headers.known_generic(loader, owner),
        budget,
    )?;
    if !needs_declared {
        return Ok((None, None));
    }
    let outcome = generic_types::declared_value_types(ir, headers, budget)?;
    let carries_generic_information = ir.declaration().is_none_or(|declaration| {
        match headers.known_generic(loader, &declaration.class_name().0) {
            Some(header) => header.states_declared_cause(declaration.identity()),
            None => true,
        }
    });
    let stated_cause = |cause: DeclaredTypesCause| {
        class_collector
            .then_some(cause)
            .filter(|_| carries_generic_information)
    };
    Ok(match outcome {
        DependencyResult::Found(types) => {
            let publish = class_collector
                || generic_types::permits_standalone_declared_types(ir, &types, budget)?;
            if publish {
                (Some(types), None)
            } else {
                (None, None)
            }
        }
        DependencyResult::Missing => (None, stated_cause(DeclaredTypesCause::Missing)),
        DependencyResult::Ambiguous => (None, stated_cause(DeclaredTypesCause::Ambiguous)),
        DependencyResult::Unknown => (None, stated_cause(DeclaredTypesCause::Unknown)),
    })
}

pub use crate::generic_source_proof::{
    ClassHeaderParentPosition, ClassHeaderParentProof, GenericDeclarationEdge,
    GenericDeclarationEdgeKind, GenericDeclarationNode, MemberRefSource, MemberUseScan,
    SameClassBodyValueSite, SameClassConstructorReceiver, SameClassFieldReceiverSource,
    SameClassFieldUse, SameClassFieldWriteSource, SameClassGenericArgumentOrigin,
    SameClassGenericArgumentSource, SameClassGenericBodyReturnSource,
    SameClassGenericMethodBodyProof, SameClassGenericMethodContract, SameClassInvokeUse,
    SameClassMemberRef, SameClassOverloadActual, SameClassOverloadCandidate,
    SameClassPublishedMethodParameters, SameClassUseFacts, binary_pool_class_name,
    body_method_local_generic_throws_declaration, charge_signature_type_proof,
    class_scope_constructor_is_candidate, class_scope_variable, class_signature_own_header_refusal,
    class_signature_source_header_is_eligible, class_signature_source_shape,
    generic_constructor_declaration, generic_declaration_components,
    generic_method_body_declaration, generic_method_declaration,
    generic_null_instance_method_declaration, generic_void_body_declaration,
    is_object_instance_method_name, member_family_generic_declaration,
    no_body_generic_method_declaration, ordinary_parameterized_declaration,
    ordinary_primitive_result_matches, overload_source_type_assignable,
    project_class_signature_source_header, prove_field_signature_source,
    prove_member_family_method_scope, prove_member_family_signature_source_slice,
    prove_no_body_generic_hierarchy, prove_same_class_generic_substitution,
    prove_selected_direct_generic_superclass, prove_selected_header_interface,
    signature_class_erasure, spell_class_header_signature_type, spell_ordinary_signature_type,
    spell_ordinary_signature_type_with_member_path, static_method_local_generic_throws_declaration,
    supported_generic_member_family_header, wildcard_array_return_matches,
};
