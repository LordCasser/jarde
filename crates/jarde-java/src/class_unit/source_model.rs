//! Pure class-source data model and text-assembly helpers owned by `jarde-java`.
//!
//! Root-crate `jarde::class_source` re-exports the public report/record vocabulary verbatim and
//! adds only `ClassSourceRequest` (which references root-crate `ClassRef`/`EnvironmentRequest`).

use jarde_jvm::ir::{AnalysisStage, NoBodyKind};
use jarde_reader::budget::{Budget, CountedBudgetDimension, Limits, UsageSnapshot};
use jarde_reader::classfile::{
    AttributeShell, Base, ClassMemberFacts, CpEntryFacts, CpEntryKind, DescriptorKind,
    ElementValueFacts, MemberHeader, MemberTableStop, TypeAnnotationFacts, attribute_facts,
    descriptor_facts,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ClassDeclarationItem, Coverage, Diagnostic, ExecutionReport, FieldItem, JvmBytes, MethodItem,
    PhysicalDefinitionId, PhysicalMethodId,
};
#[cfg(test)]
use jarde_reader::model::{JvmString, TerminationReason};
#[cfg(test)]
use jarde_reader::signature::TypeParameter;
use jarde_reader::signature::{
    SignatureType, TypeArgument, TypeParameterErasure, parse_class_signature,
    parse_field_signature, parse_method_signature, prove_class_signature_erasure,
    prove_field_signature_erasure_with_class_scope,
    prove_method_signature_erasure_with_class_scope,
};
use jarde_reader::view::PhysicalView;
use serde::Serialize;

use crate::class_unit::ClassGenericHeader;
use crate::class_unit::GenericSignatureDisposition;
#[cfg(test)]
use crate::class_unit::channels::generic_decl::spell_ordinary_signature_type_with_member_path;
pub use crate::class_unit::channels::generic_decl::{
    ClassHeaderParentPosition, ClassHeaderParentProof, GenericDeclarationEdge,
    GenericDeclarationEdgeKind, GenericDeclarationNode, SameClassBodyValueSite,
    SameClassConstructorReceiver, SameClassFieldReceiverSource, SameClassFieldUse,
    SameClassFieldWriteSource, SameClassGenericArgumentOrigin, SameClassGenericArgumentSource,
    SameClassGenericBodyReturnSource, SameClassGenericMethodBodyProof,
    SameClassGenericMethodContract, SameClassInvokeUse, SameClassMemberRef,
    SameClassOverloadCandidate, SameClassPublishedMethodParameters, SameClassUseFacts,
    binary_pool_class_name, class_scope_variable, generic_declaration_components,
    is_object_instance_method_name, signature_class_erasure, spell_ordinary_signature_type,
};
#[cfg(test)]
use crate::class_unit::channels::generic_decl::{
    SameClassOverloadActual, ordinary_primitive_result_matches, overload_source_type_assignable,
    prove_same_class_generic_substitution, spell_class_header_signature_type,
    wildcard_array_return_matches,
};
use crate::class_unit::channels::metadata_unit::{
    MemberDefault, ModuleAnnotationFacts, TypeAnnotationContext, TypeUseOwner,
    resolve_constant_value, spell_member_annotation_uses, spell_parameter_annotation_uses,
    spell_type_annotation_uses,
};
pub use crate::class_unit::channels::source_proof::EnumConstructorSourceTail;
use crate::class_unit::source_stop_code as stop_code;
use crate::class_unit::{
    ClassSourceMap, EnumConstructorSignature, EnumConstructorSignatures, GenericMethodBodyProofs,
    GenericSignatureDispositions, RootClassHeader, RootClassUnit, WrittenRoot, write_root_class,
};
#[cfg(test)]
use crate::declaration::method_arguments as arguments;
use crate::declaration::method_descriptor;
pub use crate::declaration::{
    ProvedMethodParameter, spellable_method_descriptor as spellable_descriptor,
};
#[cfg(test)]
use crate::generic_source_proof::prove_same_class_overload_argument_upcasts;
#[cfg(test)]
use crate::names::legal_package_name;
use crate::names::source_identifier;
pub use crate::names::written_name;
use crate::report::TypedFunctionalKind;
use crate::report::{GenericConstructorCandidate, GenericReturnCandidate, GenericReturnValue};
#[cfg(test)]
use crate::{NameTable, SlotEvidence};
use crate::{RecoveryContent, RecoveryFacts, RecoveryReport, comment_text, is_java_identifier};

pub use crate::class_unit::model::{
    ClassSourceAssemblyContext, read_class_source_assembly_context,
};
use crate::names::SourceClassNames;
#[cfg(test)]
use crate::names::class_package_name as package_name;
#[cfg(test)]
use crate::names::class_simple_name as simple_name;
pub use jarde_reader::classfile::ResolvedInnerClass;

// ---------------------------------------------------------------------------------------------
// The report
// ---------------------------------------------------------------------------------------------

/// The class-level declaration of one class-source report, and the Java spelling the assembled text
/// opens with.
///
/// The item is the one the class read published — the same read
/// `ClassViewReport::declaration` answers with — so the physical definition, the facts the
/// class file's own header states, whether the entry's path agrees with the declared name and where
/// the member walk stopped all keep the meaning they have there. `name` and `declaration` add the
/// spelling, and nothing else: they are derived from `item.declaration` alone.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceDeclaration {
    /// The class-level item of the read this report presents.
    pub item: ClassDeclarationItem,
    /// The class's own name, as its declaration spells it: the simple name `this_class` states —
    /// everything after the last `/` of the internal name, with `$` **kept**, so `p/Outer$Inner` is
    /// `Outer$Inner` and `p/More17$1` is `More17$1`.
    ///
    /// The package the rest of the name states is written as the text's own `package` statement (see
    /// [`ClassSourceReport::text`]) and never as a qualification of this name, and a constructor is
    /// spelled with this name rather than with the internal one. The internal name itself stays in
    /// [`Self::item`], so the bytes the class file states and the one line spelled from them are
    /// published side by side. A class `Signature` can replace the header spelling only after its
    /// variable scope and physical parent identities have been proved; the raw attribute and any
    /// refusal remain alongside the projected text.
    pub name: String,
    /// The declaration line the assembled text opens with, without its opening brace (for example
    /// `public class Base extends java.lang.Object implements p.Marker`).
    ///
    /// Only the flags Java source spells are written (`public`/`protected`/`private`, `abstract`,
    /// `final`, `strictfp`); the raw `access_flags` stay in [`Self::item`], and the bits that are not
    /// source keywords (`ACC_SUPER`, `ACC_SYNTHETIC`, `ACC_MODULE`) are not invented into text.
    /// An ordinary interface's `extends` list is the interfaces the class file declares — its
    /// `super_class` is `java/lang/Object` by the format's own rule, so it is not written as a
    /// superclass. A canonical annotation's implicit `java/lang/annotation/Annotation` remains in
    /// [`Self::item`] and is not written into its `@interface` header. The name of every type the
    /// header does write is the internal name the pool states, `/` written as `.`; only the class's
    /// **own** name is the simple one (see [`Self::name`]).
    pub declaration: String,
    /// Class-level Runtime*Annotations shells and the complete value facts read from each.
    pub annotation_attributes: Vec<ClassAnnotationAttribute>,
    /// Complete class-level annotation uses this presentation can spell, in physical attribute
    /// order and then attribute entry order.
    pub annotation_uses: Vec<String>,
    /// One refusal for every class-level annotation that cannot be faithfully represented in Java.
    pub annotation_refusals: Vec<String>,
    /// The class's own generic Signature, when its attribute could be read.
    pub generic_signature: Option<JvmBytes>,
    /// Why the class Signature could not be published as a complete Java header.
    pub generic_refusal: Option<String>,
}

pub use crate::report::{
    ClassAnnotationAttribute, MemberAnnotationAttribute, MemberAnnotationUses,
    ParameterAnnotationAttribute, ParameterAnnotationUses, TypeAnnotationAttribute,
    TypeAnnotationUse, TypeAnnotationUses,
};

/// The raw member annotation facts handed from the one member-table read to its declaration writer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MemberAnnotationFacts {
    pub declaration: MemberAnnotationUses,
    pub parameters: ParameterAnnotationUses,
    pub type_uses: TypeAnnotationUses,
}

/// Parsed annotation facts and local attribute errors from one member's annotation shells.
pub struct MemberAnnotationRead {
    pub facts: MemberAnnotationFacts,
    pub errors: Vec<Error>,
}

/// One field of the presented class, with the spelling the assembled text writes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceField {
    /// The field record of the class read: its table position, its physical identity, its own raw
    /// name and descriptor, and its access flags.
    pub item: FieldItem,
    /// The declaration the text writes for this field, without its terminating `;`. `None` exactly
    /// when the field's raw descriptor is not one this presentation can read as a field descriptor
    /// (JVMS 4.3.2): the text then writes only the markers.
    ///
    /// The field's own `ConstantValue` attribute (JVMS 4.7.2), when it declares one and states a
    /// value this presentation has a literal for, is written as this declaration's initializer
    /// (`static final int N = 3`). For a proved ordinary-interface group, its same-run `<clinit>`
    /// RHS is appended here only after every fragment has been emitted successfully; the field
    /// remains in this vector at its original physical table index. A proved enum group changes
    /// only assembled source text: enum constants have no fabricated field records, while every
    /// physical field (including the backing array) remains here at its original index. A proven
    /// field `Signature` can replace the descriptor type while keeping the physical field identity
    /// in [`Self::item`].
    pub declaration: Option<String>,
    /// Whether a field `Signature` has been accepted and published into `declaration`.
    ///
    /// This records the successful proof outcome directly; consumers must not infer it from the
    /// explanatory marker text. A later refusal does not clear the fact while the previously
    /// projected declaration remains published.
    pub generic_signature_projected: bool,
    /// The field's own declaration annotation attributes, their complete values, spellings, and
    /// any annotation-level refusal.
    pub annotations: MemberAnnotationUses,
    /// Type annotation attributes physically owned by this field.
    pub type_annotations: TypeAnnotationUses,
    /// Every `// jarde:` marker the text carries for this field, in the order it writes them, each
    /// one line: an unspellable raw name/descriptor, a refused `ConstantValue`, or the field
    /// `Signature` projection decision.
    /// Empty when no such explanation is needed.
    pub markers: Vec<String>,
}

/// One method of the presented class: the record of the class read, the spelling of its declaration,
/// the text this presentation wrote for it, and the result of its own body's run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceMethod {
    /// The method record of the class read: its table position, its physical identity a single-method
    /// recovery request consumes directly, its own raw name and descriptor, its access flags, and
    /// what its declaration says about its body ([`jarde_reader::model::MemberBodyEvidence`]).
    pub item: MethodItem,
    /// The `abstract`/`native` kind the member's own flags declare, when they declare one. `Some`
    /// exactly when the member declares no `Code` attribute *and* says which of the two it is; a
    /// member that declares neither is `None`, which is what the bytes state.
    pub no_body_kind: Option<NoBodyKind>,
    /// The Java spelling of this physical member, without its opening brace and without a
    /// terminating `;`. `None` exactly when the member's raw descriptor is not one this presentation
    /// can read as a method descriptor (JVMS 4.3.3), in which case no declaration is written and
    /// [`Self::outcome`] is [`ClassSourceOutcome::Unspelled`]. An admitted bridge keeps this physical
    /// spelling here while [`Self::text`] carries its projection explanation.
    ///
    /// A member named `<init>` is spelled as the constructor it is (the class's own name, no return
    /// type), and `<clinit>` as Java's static initializer block (`static`), each with a marker that
    /// names the raw member it came from. A proved enum group may omit its physical constructor,
    /// helpers, and `<clinit>` from assembled source, but their method-table entries and original
    /// outcomes remain here; the projection does not create replacement method records.
    pub declaration: Option<String>,
    /// The method's own declaration annotation attributes, values, spellings, and refusals.
    pub annotations: MemberAnnotationUses,
    /// The method's own parameter annotation attributes, in descriptor-position order when the
    /// attribute's `u1 num_parameters` proves that mapping.
    pub parameter_annotations: ParameterAnnotationUses,
    /// Type annotation attributes physically owned by this method.
    pub type_annotations: TypeAnnotationUses,
    /// The member's own text in the assembled source: its optional marker, its declaration and
    /// either its block or its `;`, or an identity-bearing bridge projection explanation. One level
    /// of indentation is already applied, so the text can be read on its own or found inside
    /// [`ClassSourceReport::text`] unchanged.
    ///
    /// A recovered body is placed by splitting the recovery artifact at its own block — the envelope
    /// comment lines the recovery layer wrote, then the statements it wrote — and indenting both one
    /// level deeper. That split is a reading of the fixpoint shape
    /// [`crate::recover`] emits; a produced artifact that does not have it is quoted line by
    /// line as comments rather than placed as if it were statements.
    pub text: String,
    /// Every `// jarde:` marker the text carries for this member, in the order it writes them, each
    /// one line: a member with no `Code` attribute, a run that stopped or produced no statement, a
    /// member that could not be spelled, the alias of a raw name Java cannot spell, a run whose
    /// analysis did not complete, or a bridge projection explanation.
    pub markers: Vec<String>,
    /// What the member's own body produced: one recovery run's report, a declaration without a body,
    /// an unspellable member, or the member-level refusal of its run.
    pub outcome: ClassSourceOutcome,
}

/// The fields changed while proving and rendering one generic-call member. Keeping this overlay
/// separate lets the class transaction stage a declaration without cloning its RecoveryReport.
/// The tentative body proof is a draft here: only a component that commits installs it in the
/// class's [`crate::class_unit::GenericMethodBodyProofs`], so no overlay read can expose it
/// as committed evidence.
#[derive(Debug, Eq, PartialEq)]
pub struct GenericCallProjectionState {
    pub declaration: Option<String>,
    pub text: String,
    pub markers: Vec<String>,
    pub same_class_generic_body_proof: Option<SameClassGenericMethodBodyProof>,
    pub generic_signature: GenericSignatureDisposition,
}

impl ClassSourceMethod {
    /// Save only the mutable projection fields before the ordinary per-member Signature attempt.
    /// The RecoveryReport, annotations, and all other source facts remain in the original record.
    /// The row's current disposition seeds the draft: the public record carries none itself.
    pub fn generic_call_projection_state(
        &self,
        disposition: GenericSignatureDisposition,
        budget: &mut Budget,
    ) -> Result<GenericCallProjectionState> {
        budget.poll()?;
        let mut copied_bytes = u64::try_from(self.text.len()).unwrap_or(u64::MAX);
        let mut copied_steps = 8u64;
        if let Some(declaration) = &self.declaration {
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(declaration.len()).unwrap_or(u64::MAX));
        }
        copied_steps =
            copied_steps.saturating_add(u64::try_from(self.markers.len()).unwrap_or(u64::MAX));
        for marker in &self.markers {
            budget.poll()?;
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(marker.len()).unwrap_or(u64::MAX));
        }
        budget.charge(CountedBudgetDimension::AnalysisSteps, copied_steps)?;
        budget.charge(CountedBudgetDimension::OutputBytes, copied_bytes)?;
        Ok(GenericCallProjectionState {
            declaration: self.declaration.clone(),
            text: self.text.clone(),
            markers: self.markers.clone(),
            same_class_generic_body_proof: None,
            generic_signature: disposition,
        })
    }

    /// Move a raw, refused or rolled-back overlay onto its physical method record. Such an overlay
    /// is a source snapshot only: a tentative body proof travels through
    /// [`Self::commit_generic_call_projection_state`], which is the one route that can make it the
    /// class's committed evidence.
    ///
    /// The row's draft disposition is stored beside the source it was decided for; the
    /// committed body proof is not this route's to touch.
    pub fn install_generic_call_projection_state(
        &mut self,
        state: GenericCallProjectionState,
        dispositions: &mut GenericSignatureDispositions,
    ) {
        dispositions.record(
            &self.item.identity,
            self.item.index,
            state.generic_signature,
        );
        self.restore_generic_call_projection_state(state);
    }

    /// Install the overlay of a component that has just committed: its staged source fields and the
    /// tentative body proof this row now owns. The class's [`GenericMethodBodyProofs`] replaces or
    /// clears exactly this row, so a draft of an uncommitted component never becomes evidence.
    pub fn commit_generic_call_projection_state(
        &mut self,
        mut state: GenericCallProjectionState,
        body_proofs: &mut GenericMethodBodyProofs,
        dispositions: &mut GenericSignatureDispositions,
    ) {
        body_proofs.record(
            &self.item.identity,
            self.item.index,
            state.same_class_generic_body_proof.take(),
        );
        self.install_generic_call_projection_state(state, dispositions);
    }

    /// Move the source fields into an overlay seeded with the caller's local disposition. The
    /// caller reads the outcome back from the overlay, so no collection is consulted.
    fn take_generic_call_projection_state(
        &mut self,
        disposition: GenericSignatureDisposition,
    ) -> GenericCallProjectionState {
        GenericCallProjectionState {
            declaration: self.declaration.take(),
            text: std::mem::take(&mut self.text),
            markers: std::mem::take(&mut self.markers),
            same_class_generic_body_proof: None,
            generic_signature: disposition,
        }
    }

    /// Move an overlay's source fields back onto the record without consulting any collection.
    fn restore_generic_call_projection_state(&mut self, state: GenericCallProjectionState) {
        self.declaration = state.declaration;
        self.text = state.text;
        self.markers = state.markers;
    }
}

impl GenericCallProjectionState {
    /// Clone a raw pre-transaction overlay for one component's isolated staging area.
    pub fn clone_raw_for_stage(&self, budget: &mut Budget) -> Result<Self> {
        budget.poll()?;
        if self.same_class_generic_body_proof.is_some() {
            return Err(Error::unsupported(
                "generic_call_projection_state_unexpected_body_proof",
                "only the raw pre-transaction overlay can seed a component stage",
            ));
        }
        let mut copied_bytes = u64::try_from(self.text.len()).unwrap_or(u64::MAX);
        let mut copied_steps = 8u64;
        if let Some(declaration) = &self.declaration {
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(declaration.len()).unwrap_or(u64::MAX));
        }
        copied_steps =
            copied_steps.saturating_add(u64::try_from(self.markers.len()).unwrap_or(u64::MAX));
        for marker in &self.markers {
            budget.poll()?;
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(marker.len()).unwrap_or(u64::MAX));
        }
        budget.charge(CountedBudgetDimension::AnalysisSteps, copied_steps)?;
        budget.charge(CountedBudgetDimension::OutputBytes, copied_bytes)?;
        Ok(Self {
            declaration: self.declaration.clone(),
            text: self.text.clone(),
            markers: self.markers.clone(),
            same_class_generic_body_proof: None,
            generic_signature: self.generic_signature,
        })
    }

    /// Stage a declared-source body beside the pre-projection descriptor record. Callers install
    /// this overlay only after all related declarations and physical consumers have passed.
    pub fn project_declared_body(
        &mut self,
        record: &ClassSourceMethod,
        declaration: String,
        body: &str,
        signature: bool,
        budget: &mut Budget,
    ) -> Result<bool> {
        let Some(placed) = artifact(body) else {
            return Ok(false);
        };
        let marker =
            "// jarde: declared source types and physical consumers committed together".to_owned();
        budget.poll()?;
        budget.charge(CountedBudgetDimension::OutputBytes, marker.len() as u64)?;
        self.markers.push(marker);
        let bytes = block_member_text_bytes(
            &declaration,
            placed.envelope,
            placed.statements,
            &self.markers,
            &record.annotations,
        );
        budget.charge(CountedBudgetDimension::OutputBytes, bytes)?;
        let Some(text) = crate::class_unit::channels::source_proof::projected_body_method_text(
            Some(&declaration),
            match &record.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report),
                _ => None,
            },
            &self.markers,
            &record.item.name,
            &record.item.descriptor,
            &record.annotations,
            body,
            Some(&declaration),
            &[],
        ) else {
            return Ok(false);
        };
        self.declaration = Some(declaration);
        self.text = text;
        self.generic_signature = if signature {
            GenericSignatureDisposition::Projected
        } else {
            GenericSignatureDisposition::Physical
        };
        Ok(true)
    }

    pub fn project_generic(
        &mut self,
        record: &ClassSourceMethod,
        declaration: String,
        signature: &[u8],
        proof: &str,
        budget: &mut Budget,
    ) -> Result<()> {
        let placed = match &record.outcome {
            ClassSourceOutcome::Recovered { report, .. } => {
                let Some(body) = artifact(&report.text) else {
                    return Ok(());
                };
                Placed::Block(body)
            }
            ClassSourceOutcome::NoBody if record.no_body_kind.is_some() => Placed::Without,
            _ => return Ok(()),
        };
        let marker = format!(
            "// jarde: generic Signature `{}` projected after descriptor erasure and {proof}",
            comment_text(&String::from_utf8_lossy(signature)),
        );
        let marker_bytes = u64::try_from(marker.len()).unwrap_or(u64::MAX);
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        budget.charge(CountedBudgetDimension::OutputBytes, marker_bytes)?;
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(self.markers.len()).unwrap_or(u64::MAX),
        )?;
        for _ in &self.markers {
            budget.poll()?;
        }
        let mut markers = std::mem::take(&mut self.markers);
        let old_marker_count = markers.len();
        markers.push(marker);
        let rendered_bytes = match &placed {
            Placed::Without => {
                declaration_member_text_bytes(&declaration, &markers, &record.annotations)
            }
            Placed::Block(body) => block_member_text_bytes(
                &declaration,
                body.envelope,
                body.statements,
                &markers,
                &record.annotations,
            ),
            Placed::Quoted(_) => unreachable!("generic Signature body is a recovered block"),
        };
        if let Err(error) = budget.charge(CountedBudgetDimension::OutputBytes, rendered_bytes) {
            markers.truncate(old_marker_count);
            self.markers = markers;
            return Err(error);
        }
        let text = prefix_method_annotations(
            match placed {
                Placed::Without => declaration_member(&declaration, &markers),
                body => block_member(&declaration, body, &markers),
            },
            &record.annotations,
        );
        self.declaration = Some(declaration);
        self.text = text;
        self.markers = markers;
        self.generic_signature = GenericSignatureDisposition::Projected;
        Ok(())
    }

    pub fn refuse_generic(
        &mut self,
        record: &ClassSourceMethod,
        reason: &str,
        budget: &mut Budget,
    ) -> Result<()> {
        let marker = format!(
            "// jarde: generic Signature projection refused for `{}`: {}",
            label(&record.item),
            comment_text(reason)
        );
        let marker_bytes = u64::try_from(marker.len()).unwrap_or(u64::MAX);
        let text_bytes = u64::try_from(self.text.len())
            .unwrap_or(u64::MAX)
            .saturating_add(marker_bytes)
            .saturating_add(5);
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        budget.charge(CountedBudgetDimension::OutputBytes, marker_bytes)?;
        budget.charge(CountedBudgetDimension::OutputBytes, text_bytes)?;
        let text = format!("    {marker}\n{}", self.text);
        self.markers.push(marker);
        self.text = text;
        self.generic_signature = GenericSignatureDisposition::Refused;
        Ok(())
    }

    pub fn project_generic_call_arguments(
        &mut self,
        record: &ClassSourceMethod,
        original_emission: &str,
        projected_emission: &str,
        markers: &[String],
        budget: &mut Budget,
    ) -> Result<bool> {
        budget.poll()?;
        let mut copied_bytes = 0u64;
        for marker in &self.markers {
            budget.poll()?;
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(marker.len()).unwrap_or(u64::MAX));
        }
        for marker in markers {
            budget.poll()?;
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(marker.len()).unwrap_or(u64::MAX));
        }
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(markers.len())
                .unwrap_or(u64::MAX)
                .saturating_add(u64::try_from(self.markers.len()).unwrap_or(u64::MAX))
                .saturating_add(1),
        )?;
        budget.charge(CountedBudgetDimension::OutputBytes, copied_bytes)?;
        let ClassSourceOutcome::Recovered { report, .. } = &record.outcome else {
            return Ok(false);
        };
        let Some(original_artifact) = artifact(&report.text) else {
            return Ok(false);
        };
        let Some(declaration) = self.declaration.as_deref() else {
            return Ok(false);
        };
        let Some(original_text) = self.lambda_projection_text(record, &report.text, &[], budget)?
        else {
            return Ok(false);
        };
        let original_matches =
            class_source_body_lines_match(original_emission, original_artifact.statements);
        if original_text != self.text || !original_matches {
            return Ok(false);
        }
        let mut all_markers = std::mem::take(&mut self.markers);
        let old_marker_count = all_markers.len();
        all_markers.extend(markers.iter().cloned());
        let rendered_bytes = block_member_text_bytes(
            declaration,
            original_artifact.envelope,
            projected_emission,
            &all_markers,
            &record.annotations,
        );
        if let Err(error) = budget.charge(CountedBudgetDimension::OutputBytes, rendered_bytes) {
            all_markers.truncate(old_marker_count);
            self.markers = all_markers;
            return Err(error);
        }
        let text = prefix_method_annotations(
            block_member(
                declaration,
                Placed::Block(Artifact {
                    envelope: original_artifact.envelope,
                    statements: projected_emission,
                }),
                &all_markers,
            ),
            &record.annotations,
        );
        self.text = text;
        self.markers = all_markers;
        Ok(true)
    }

    fn lambda_projection_text(
        &self,
        record: &ClassSourceMethod,
        recovery_text: &str,
        markers: &[String],
        budget: &mut Budget,
    ) -> Result<Option<String>> {
        budget.poll()?;
        let Some(declaration) = self.declaration.as_deref() else {
            return Ok(None);
        };
        let Some(artifact) = artifact(recovery_text) else {
            return Ok(None);
        };
        let mut copied_bytes = 0u64;
        for marker in &self.markers {
            budget.poll()?;
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(marker.len()).unwrap_or(u64::MAX));
        }
        for marker in markers {
            budget.poll()?;
            copied_bytes =
                copied_bytes.saturating_add(u64::try_from(marker.len()).unwrap_or(u64::MAX));
        }
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(self.markers.len())
                .unwrap_or(u64::MAX)
                .saturating_add(u64::try_from(markers.len()).unwrap_or(u64::MAX)),
        )?;
        budget.charge(CountedBudgetDimension::OutputBytes, copied_bytes)?;
        budget.charge(
            CountedBudgetDimension::OutputBytes,
            block_member_text_bytes(
                declaration,
                artifact.envelope,
                artifact.statements,
                &self.markers,
                &record.annotations,
            ),
        )?;
        let mut all_markers = self.markers.clone();
        all_markers.extend(markers.iter().cloned());
        Ok(Some(prefix_method_annotations(
            block_member(declaration, Placed::Block(artifact), &all_markers),
            &record.annotations,
        )))
    }
}

/// The analysis half of one member's run, as this report publishes it.
///
/// The recovery report carries the other half — the artifact and its planes — and this is the part
/// of the run that is the analysis's own: the execution plane (which is where a stage that stopped
/// is stated, including a stop that still left the recovery layer enough tables to produce
/// something) and how many diagnostics the run published. The whole analysis report is not copied:
/// a caller that wants it re-runs the member with `Engine::recover_method`, which is the
/// same run by construction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceRunFacts {
    /// The execution plane of the member's own analysis run.
    pub execution: ExecutionReport,
    /// How many diagnostics that run published.
    pub diagnostics: u64,
}

/// What one member's body produced.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClassSourceOutcome {
    /// One recovery run over this member's body: the analysis of the member and the presentation of
    /// that same run's payload, which is exactly what one `Engine::recover_method` request
    /// answers with. `report` may hold a stop and no text (`jre_ir_table_missing`, a refused output
    /// charge, a cancellation) — the marker and [`ClassSourceReport::execution`] state that this
    /// member body is not part of the presentation.
    Recovered {
        /// The presentation of the run's own payload: the Java text, its segment table, its
        /// content classification, its quality and the planes of the run.
        ///
        /// The text here is the artifact as the recovery layer wrote it — a method **body**, with
        /// its own envelope comments and its own positions — while [`ClassSourceMethod::text`] is
        /// that artifact placed inside this presentation. The segment table's offsets are therefore
        /// offsets of *this* text. A class-map record, when one is published, is the writer's
        /// translation of one of these spans, not a second table stored here.
        report: Box<RecoveryReport>,
        /// The analysis half of the same run.
        analysis: ClassSourceRunFacts,
    },
    /// The member declares no `Code` attribute: no run was performed, no body attempt was charged,
    /// and no empty body is invented for it. This is a declaration and never a stop — the class is
    /// presented whole beside it — which is why it carries no execution plane of its own.
    NoBody,
    /// The member's raw descriptor is not one this presentation can read as the descriptor of its
    /// kind: no declaration was written, no run was performed, and the member's record keeps the
    /// bytes.
    ///
    /// This is not a stop of the request and not a failure of a read — nothing was read — and it is
    /// deliberately not counted as work that was skipped either (see
    /// [`ClassSourceReport::coverage`]): a member whose bytes are not a descriptor at all is outside
    /// the schema this presentation serves, and the marker it carries is where that is stated.
    Unspelled,
    /// The member's own run was refused before it produced a report: a charge the budget refused, a
    /// cancellation, or a failure of the run's own read. The refusal is this member's own — the
    /// members beside it keep their results (A13) — and its execution plane closes the report's when
    /// the refusal ended the whole request.
    Refused {
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    },
}

/// One class presented as Java source, with the facts it was spelled from.
///
/// `text` is the assembled source: the class declaration, then its fields (in proved `<clinit>` write
/// order for a projected static group, otherwise in physical field-table order), then
/// its methods in the order the class file's own method table declares them. A fully projected
/// proved static initializer is omitted from assembled source, but remains in `methods` with its
/// original recovery result. A proved enum group likewise changes only this assembled text: its
/// constants and source constructor replace the proved compiler-generated declarations, and a
/// narrowly proved static suffix may replace the matching `<clinit>` statements. Every physical
/// `fields` and `methods` item, table index, identity, and member outcome remains in this report's
/// vectors and JSON; member recovery reports keep their own source maps anchored to the original
/// bytecode. A stopped or refused enum proof leaves the whole enum group in its physical form.
/// `fields` always keeps physical field-table order; `methods` keeps the method-table order and
/// original recovery results. The planes are the request's own: `limits` is
/// the complete effective configuration, `usage` what that configuration was charged, `coverage`
/// the class and member tables this request read beside the members it attempted a body for, and
/// `execution` the merge of every stop of the request.
/// A proved direct member identity is retained in `member_family` with a separate child physical
/// report. A closed source projection replaces only this root report's text; child text, physical
/// methods, outcomes and their method-local source maps remain unchanged.
///
/// One member's stop does not end the class: a member whose recovery stopped keeps its own result
/// and the members beside it are still presented, exactly as a class view keeps the bodies beside a
/// stopped one. What a stopped member *does* do is make [`Self::execution`] non-`Complete`, so a
/// class whose presentation is partial is never published as a complete one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceReport {
    pub source_target: crate::SourceTarget,
    pub runtime_profile: jarde_reader::view::RuntimeProfile,
    /// The physical view this presentation read.
    pub view: PhysicalView,
    /// The physical definition this presentation is of: the identity a later read consumes.
    pub class: PhysicalDefinitionId,
    /// The class-level declaration, or `None` when the item charge for it was refused. The same read
    /// established the facts either way; a report that could not pay for its own declaration
    /// publishes nothing else — no field, no member, no text — and states the stop in `execution`
    /// and `diagnostics`.
    pub declaration: Option<ClassSourceDeclaration>,
    /// The analysis stages every member's run was asked for, in phase order: the recovery
    /// operation's own table (`MethodOperation::Recovery`), published so a caller can
    /// reproduce one member's run with `Engine::recover_method` and read the same schedule.
    pub stages: Vec<AnalysisStage>,
    /// The fields of the class read, in physical field-table order, each with its spelling.
    pub fields: Vec<ClassSourceField>,
    /// The methods of the class read, in the order its method table declares them, each with the
    /// result of its own run.
    pub methods: Vec<ClassSourceMethod>,
    /// Names written only in the assembled source, anchored to their physical method and field.
    pub integer_constant_projections: Vec<MemberFamilyDerivedProjection>,
    /// Source-only direct override hints, each anchored to the child and selected parent methods.
    /// Neither method's physical annotation attributes are changed.
    pub direct_override_proofs: Vec<ClassSourceDirectOverrideProof>,
    /// Direct member evidence for this request. A prepared child keeps its own physical class,
    /// member table, coverage, execution and source maps. Its `usage` is the cumulative snapshot
    /// of the *same* request budget at the end of that child's preparation.
    pub member_family: ClassSourceMemberFamily,
    /// A separately proved, narrow nested enum source projection. Each enum keeps its own
    /// physical report; projecting it only changes the owner's assembled text.
    pub nested_enum_family: ClassSourceNestedEnumFamily,
    /// A separately proved direct member annotation. Its child remains a physical report even
    /// when the owner's assembled source contains the declaration.
    pub nested_annotation_family: ClassSourceNestedAnnotationFamily,
    /// The bounded anonymous-interface expression projection, with ranges in `text` and anchors
    /// to the physical root/child method sites that supplied each generated expression.
    pub anonymous_interface_projection: ClassSourceAnonymousInterfaceProjection,
    /// Same-run class-level bridge admission results. These are adapter evidence for the
    /// subsequent source projection and remain visible beside the physical method records.
    #[doc(hidden)]
    pub bridge_proofs: Vec<ClassSourceBridgeProof>,
    /// Cross-class enum-switch mapping decisions from this class-source run, including refusals.
    #[doc(hidden)]
    pub enum_switch_proofs: Vec<ClassSourceEnumSwitchProof>,
    /// The all-or-nothing proof result for ordinary Java 8 static field initializers. The
    /// proof's field indices and write positions remain available beside the projected declarations;
    /// the original method records and recovery reports are retained in [`Self::methods`].
    pub initializer_proof: ClassSourceInitializerProof,
    /// The class-text projection inputs this report's assembled [`Self::text`] was staged with,
    /// retained as facts of the first pass so the member-fold channel can re-project the same
    /// text byte-for-byte (see [`ClassSourceProjectionInputs`]). Absent when the first pass
    /// staged no projection beside the physical member records.
    #[serde(skip_serializing_if = "ClassSourceProjectionInputs::is_empty")]
    pub projection_inputs: ClassSourceProjectionInputs,
    /// The assembled Java source. Empty exactly when [`Self::declaration`] is `None`. A proved
    /// member projection contains one root source unit with a nested child declaration; refusal
    /// retains this root's physical text. The narrow derived ranges in `member_family` refer to
    /// this string; method-local recovery maps still refer only to their own recovery text.
    pub text: String,
    /// Derived ranges bound to the current [`Self::text`]. Every record slices that string on a
    /// UTF-8 boundary. Replacing `text` rebinds or clears this map; it is not part of the JSON
    /// report. A missing field deserializes as an empty map.
    #[serde(skip)]
    pub class_map: crate::class_unit::ClassSourceMap,
    /// The complete effective limits this request ran under.
    pub limits: Limits,
    /// What those limits were charged, in the engine's own dimensions.
    ///
    /// The snapshot is cumulative for this request. Binding and preparing each physical class
    /// charge their own reads and bodies; when `member_family` contains a child, this root snapshot
    /// also includes the child's work. The child's `usage` is an earlier cumulative snapshot of the
    /// same budget, not a separately reset counter.
    pub usage: UsageSnapshot,
    /// Which class and member records this request read, and how many members it attempted a body
    /// for (`class_source_bodies`, in the method table's own coordinates).
    ///
    /// The class and member ranges are `ClassViewReport::coverage`'s own, under the same
    /// labels and with the same rule for their state: the structure plane is `CompleteWithinSchema`
    /// when the read reached its ends, and a member whose own run stopped below does not rewrite it.
    /// This operation's range counts the members it *could* run a body for — one that declares a
    /// `Code` attribute and whose descriptor it can read — scanned up to the runs it entered and
    /// skipped from there to the end, and the dimension is `Partial` whenever such a member was left
    /// without a run: a stop of the request before it, a body attempt the budget refused, the
    /// preparation of the class failing, or a class that could not be prepared at all.
    ///
    /// A member that declares no body is outside that range, which is the same rule the class view
    /// applies to a body nobody asked for: a declaration is not a body attempt. A member whose bytes
    /// are not a method descriptor is outside it too — such a member is published as
    /// [`ClassSourceOutcome::Unspelled`], which is a statement about the bytes rather than work this
    /// presentation left undone.
    pub coverage: Coverage,
    /// The merge of every plane this request published: the name search, the class read, the member
    /// table's own stop, every member's run and any selected child preparation. Each child report
    /// separately preserves its physical execution state.
    pub execution: ExecutionReport,
    /// The class-level diagnostics this presentation re-publishes: the class read's own (a path that
    /// disagrees with the declared name, a member table that stopped) and one for each stop this
    /// presentation itself took over the member items.
    ///
    /// A member-level failure is deliberately not copied here: a refused member keeps its own
    /// diagnostic inside its record ([`ClassSourceOutcome::Refused`]) and the stop it states, exactly
    /// as a class view keeps a refused body's — one finding has one home, and the class's own list
    /// stays the list of things that happened to the class.
    pub diagnostics: Vec<Diagnostic>,
}

impl ClassSourceReport {
    /// Rewrites [`Self::text`] with proof-preserving ergonomic presentation rules, rebinds
    /// [`Self::class_map`] to the rewritten text in [`crate::ClassSourceMapState::NotRequested`]
    /// state, and clears all top-level canonical byte-offset slices so serialized JSON never
    /// exposes ranges pointing into mismatched bytes.
    ///
    /// Per-method recovery records (`self.methods[i].outcome`) and nested physical child reports
    /// remain bound to their own canonical texts.
    pub fn apply_ergonomic_style(
        &mut self,
        same_package_types: Option<&std::collections::BTreeSet<String>>,
    ) {
        self.text =
            crate::format_ergonomic_source_with_import_scope(&self.text, same_package_types);
        self.class_map = ClassSourceMap::bind_full(
            &self.text,
            crate::ClassSourceMapState::NotRequested,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .expect("an empty class source map binds to any UTF-8 text");
        self.integer_constant_projections.clear();
        match &mut self.member_family {
            ClassSourceMemberFamily::Absent
            | ClassSourceMemberFamily::Refused { .. }
            | ClassSourceMemberFamily::RefusedPair { .. } => {}
            ClassSourceMemberFamily::Prepared { projection, .. }
            | ClassSourceMemberFamily::PreparedPair { projection, .. }
            | ClassSourceMemberFamily::PreparedStatic { projection, .. }
            | ClassSourceMemberFamily::PreparedFold { projection, .. } => match projection {
                ClassSourceMemberProjection::Refused { .. } => {}
                ClassSourceMemberProjection::Projected { derived } => derived.clear(),
            },
        }
        match &mut self.nested_enum_family {
            ClassSourceNestedEnumFamily::Absent | ClassSourceNestedEnumFamily::Refused { .. } => {}
            ClassSourceNestedEnumFamily::Prepared { projection, .. } => match projection {
                ClassSourceNestedEnumProjection::Refused { .. } => {}
                ClassSourceNestedEnumProjection::Projected { derived } => derived.clear(),
            },
        }
        match &mut self.nested_annotation_family {
            ClassSourceNestedAnnotationFamily::Absent
            | ClassSourceNestedAnnotationFamily::Refused { .. } => {}
            ClassSourceNestedAnnotationFamily::Prepared { projection, .. } => match projection {
                ClassSourceNestedAnnotationProjection::Refused { .. } => {}
                ClassSourceNestedAnnotationProjection::Projected { derived } => derived.clear(),
            },
        }
        match &mut self.anonymous_interface_projection {
            ClassSourceAnonymousInterfaceProjection::Absent
            | ClassSourceAnonymousInterfaceProjection::Refused { .. } => {}
            ClassSourceAnonymousInterfaceProjection::Projected { derived } => derived.clear(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceDirectOverrideProof {
    pub child: jarde_reader::model::PhysicalMethodId,
    pub parent: jarde_reader::model::PhysicalMethodId,
}

/// Prepared family identity, capture and calls are independent of the final source projection.
/// Only `projection: Projected` states that the root text contains a nested declaration. The
/// separate child report always retains its physical text and method-local source maps.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceMemberFamily {
    Absent,
    Refused {
        reason: String,
        /// A resolved child is retained even when the two physical rows disagree.
        child: Option<Box<ClassSourceReport>>,
    },
    RefusedPair {
        reason: String,
        /// Every child physically prepared before the joint proof refused.
        children: Vec<Box<ClassSourceReport>>,
    },
    Prepared {
        relation: Box<ClassSourceMemberRelation>,
        child: Box<ClassSourceReport>,
        /// Capture evidence only; a refused capture keeps both physical reports intact.
        capture: ClassSourceMemberCapture,
        /// Family-local construction verdicts; original method bodies remain physical.
        calls: ClassSourceMemberCalls,
        /// Source-unit projection is separate from the physical relation and local certificates.
        projection: ClassSourceMemberProjection,
    },
    PreparedPair {
        /// The root's InnerClasses order, retained with each selected physical child.
        members: Box<[ClassSourceMemberChild; 2]>,
        projection: ClassSourceMemberProjection,
    },
    /// The direct static member family a fold projection renders: every child stays its own
    /// physical report, and only `projection: Projected` states that the root's text carries
    /// the nested declarations. The members are in the root's InnerClasses row order.
    PreparedStatic {
        members: Vec<ClassSourceMemberChild>,
        projection: ClassSourceMemberProjection,
    },
    /// The member family a fold projection renders with proved non-static rows beside its
    /// static ones: the root's text carries every nested declaration, the synthetic outer
    /// capture (constructor parameter, field and write) is elided inside that scope, and the
    /// javac access bridges the family proved are hidden with their call sites re-spelled. The
    /// members are in the root's InnerClasses row order.
    PreparedFold {
        members: Vec<ClassSourceMemberChild>,
        projection: ClassSourceMemberProjection,
    },
}

/// One selected physical child retained beside its proved relation, in the order the root's
/// own `InnerClasses` table states. The declaration pair and the static fold family share it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ClassSourceMemberChild {
    pub relation: ClassSourceMemberRelation,
    pub child: Box<ClassSourceReport>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceNestedEnumFamily {
    Absent,
    Refused {
        reason: String,
        #[serde(skip)]
        child: Option<Box<ClassSourceReport>>,
    },
    Prepared {
        relation: Box<ClassSourceMemberRelation>,
        #[serde(skip)]
        child: Box<ClassSourceReport>,
        projection: ClassSourceNestedEnumProjection,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceNestedEnumProjection {
    Refused {
        reason: String,
    },
    Projected {
        derived: Vec<MemberFamilyDerivedProjection>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceNestedAnnotationFamily {
    Absent,
    Refused {
        reason: String,
        #[serde(skip)]
        child: Option<Box<ClassSourceReport>>,
    },
    Prepared {
        relation: Box<ClassSourceMemberRelation>,
        #[serde(skip)]
        child: Box<ClassSourceReport>,
        projection: ClassSourceNestedAnnotationProjection,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceNestedAnnotationProjection {
    Refused {
        reason: String,
    },
    Projected {
        derived: Vec<MemberFamilyDerivedProjection>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceAnonymousInterfaceProjection {
    Absent,
    Refused {
        reason: String,
    },
    Projected {
        derived: Vec<MemberFamilyDerivedProjection>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceMemberProjection {
    Refused {
        reason: String,
    },
    Projected {
        derived: Vec<MemberFamilyDerivedProjection>,
    },
}

pub use crate::source_map::{
    MemberFamilyDerivedKind, MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceMemberCalls {
    Proved {
        sites: Vec<MemberCallProof>,
    },
    StaticProved {
        sites: Vec<StaticMemberCallProof>,
    },
    StaticDeclarationOnly,
    Refused {
        reason: String,
        sites: Vec<MemberCallProof>,
        refusals: Vec<MemberCallRefusal>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StaticMemberCallProof {
    pub caller: PhysicalMethodId,
    pub allocation_bci: u32,
    pub copy_bci: u32,
    pub constructor_bci: u32,
    pub constructor: PhysicalMethodId,
}

pub use crate::class_unit::model::{
    MemberCallProof, OuterSuperBridgeClosureProof, OuterSuperBridgeProof, OuterSuperCallProof,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemberCallRefusal {
    pub caller: PhysicalMethodId,
    pub allocation_bci: u32,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceMemberCapture {
    Proved {
        proof: Box<MemberCaptureProof>,
    },
    StaticNoCapture,
    /// The physical relation is proved, but no constructor use target is claimed.
    StaticDeclaration,
    Refused {
        reason: String,
    },
}

pub use crate::class_unit::model::{MemberCaptureProof, MemberCaptureRead};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceMemberRelation {
    pub root: PhysicalDefinitionId,
    pub child: PhysicalDefinitionId,
    pub simple_name: String,
    /// Source modifiers come from the matching InnerClasses rows, not child class access flags.
    pub access_flags: u16,
}

pub use crate::bridge::ClassSourceBridgeProof;
pub use crate::class_unit::channels::initializers::{
    ClassSourceInitializerField, ClassSourceInitializerProof,
};
pub use crate::class_unit::model::{ClassSourceEnumSwitchEntry, ClassSourceEnumSwitchProof};

pub type ClassSourceEnumConstantProof =
    crate::class_unit::channels::enum_unit::ClassSourceEnumConstantProof<ClassSourceMethod>;
pub type ProvedEnumConstantGroup =
    crate::class_unit::channels::enum_unit::ProvedEnumConstantGroup<ClassSourceMethod>;
pub type ProvedEnumConstantBodyGroup =
    crate::class_unit::channels::enum_unit::ProvedEnumConstantBodyGroup<ClassSourceMethod>;
pub type ProvedEnumBodyConstant =
    crate::class_unit::channels::enum_unit::ProvedEnumBodyConstant<ClassSourceMethod>;

/// The class-text projection inputs one root's assembled [`ClassSourceReport::text`] was staged
/// with, retained as the facts of that first pass — never recomputed, and never a second decision.
///
/// The first pass assembles its text from the physical member records plus a handful of same-run
/// side channels (omitted helper members, marker lines, substituted member texts, an enum-constant
/// projection and a proved initializer field order). Those channels live in the assembly context
/// alone, so a later projection of the same report — the member fold's root re-projection — could
/// previously rebuild only the physical text and had to refuse whenever the first pass had staged
/// anything else. Retaining them here closes that gap the only sound way it can be closed: as
/// facts. Every entry is what the first pass actually wrote (a text, an index, a marker line), and
/// the consumer's re-projection is byte-equal to the first pass or it is refused.
///
/// The field is absent from the serialized report when every channel is empty — the class without
/// any of these projections serializes exactly as it did before this field existed.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceProjectionInputs {
    /// Physical method indices the assembled text omits entirely: proved array-constructor
    /// helpers and omitted lambda companions, whose every class-wide use a projection rewrote,
    /// and a `<clinit>` the assert projection left empty. The member records themselves stay in
    /// [`ClassSourceReport::methods`].
    pub omitted_methods: Vec<u64>,
    /// Physical field indices the assembled text omits: the javac assert switch field, hidden
    /// with its whole pattern (initialization line and every guard) proved rewritten to `assert`
    /// statements. The field records themselves stay in [`ClassSourceReport::fields`].
    pub hidden_fields: Vec<u64>,
    /// The marker lines the assembled text carries at the top of the class body, in order.
    pub markers: Vec<String>,
    /// The composed member texts the assembled text substitutes for those members' physical
    /// ones: each entry is the exact text the first pass placed (declaration, markers, body).
    pub member_texts: Vec<ClassSourceProjectedMemberText>,
    /// The root's own proved enum-constant projection, as the texts it staged.
    pub enum_projection: Option<ClassSourceEnumProjectionTexts>,
    /// Synthetic `$SwitchMap` helper definitions proved exclusively consumed by this class's
    /// projected enum switches (and, when reused by javac 8 as a synthetic access-constructor
    /// marker, its proved-folded nested enum bridges). Not serialized on the JSON wire.
    #[serde(skip)]
    pub folded_enum_switch_helpers: Vec<PhysicalDefinitionId>,
}

impl ClassSourceProjectionInputs {
    /// Whether every channel is empty: the serialized form of a class without projections.
    pub fn is_empty(&self) -> bool {
        self.omitted_methods.is_empty()
            && self.hidden_fields.is_empty()
            && self.markers.is_empty()
            && self.member_texts.is_empty()
            && self.enum_projection.is_none()
    }
}

/// The projection texts `jarde_java` owns: a member's projected text, its re-spellable emission
/// and the emission's anchors, as the first pass placed them into the assembled class text; the
/// root's own enum-constant projection, as the texts it staged.
pub use crate::class_unit::model::{
    ClassSourceBodySegment, ClassSourceEnumConstructorText, ClassSourceEnumProjectionTexts,
    ClassSourceProjectedMemberEmission, ClassSourceProjectedMemberText,
};

// ---------------------------------------------------------------------------------------------
// The class file's flags, as source spells them
// ---------------------------------------------------------------------------------------------
//
// One table per declaration position (JVMS 4.1-B for a class, 4.5-A for a field, 4.6-A for a
// method), read here in one vocabulary: a modifier list has to read every bit of the one table it
// belongs to, so the bits are stated together rather than one part named from another layer and the
// rest from here. What is *not* restated is any rule about them: which of the three visibilities
// wins, that an interface is abstract by its kind, and that a body-less member is `abstract` or
// `native` are all read from the same table, below.

/// `ACC_PUBLIC` (JVMS 4.1-B), as the tests' own flag vocabulary.
#[cfg(test)]
const ACC_PUBLIC: u16 = 0x0001;
/// `ACC_FINAL` (JVMS 4.1-B).
const ACC_FINAL: u16 = 0x0010;
/// `ACC_STATIC` (JVMS 4.1-B/4.5-A/4.6-A): a class's own `static` describes a nesting this
/// presentation does not claim, so only a member's is written.
const ACC_STATIC: u16 = 0x0008;
/// `ACC_VARARGS` (JVMS 4.6-A) in a *method's* own `access_flags`, stating
/// that the member's last parameter is the variable-arity one. It is read where the parameter list
/// is spelled ([`method_descriptor`]) and nowhere else.
const ACC_VARARGS: u16 = 0x0080;
/// `ACC_INTERFACE` (JVMS 4.1-B).
const ACC_INTERFACE: u16 = 0x0200;
/// `ACC_ANNOTATION` (JVMS 4.1-B).
const ACC_ANNOTATION: u16 = 0x2000;
/// `ACC_ENUM` (JVMS 4.1-B): a class declared `enum`, or a field holding an enum constant.
const ACC_ENUM: u16 = 0x4000;

fn is_static(access_flags: u16) -> bool {
    access_flags & ACC_STATIC != 0
}

// ---------------------------------------------------------------------------------------------
// Names and descriptors, as Java source spells them
// ---------------------------------------------------------------------------------------------

/// One internal name as source spells a **reference** to it: `/` becomes `.` and nothing else
/// happens.
///
/// This is the spelling of every type a declaration names and does not declare: a `super_class`, the
/// interfaces of an `implements`/`extends` list, and a member's own `throws` clause. The one change
/// is deliberate. Turning `p.Outer$Inner` into a nesting relation, or splitting a name into a
/// package and a simple name, would be inventing structure the class file does not state; `$` is a
/// legal Java identifier character, and the name stays the one the bytes carry.
fn class_name(raw: &[u8]) -> Option<String> {
    crate::names::source_class_name(&JvmBytes(raw.to_vec()))
}

/// One field descriptor as Java source spells it (JVMS 4.3.2), or `None` when the bytes are not
/// that production. Tests spell field descriptors from literals; the assembly paths read
/// [`crate::declaration::field_type`] where their descriptors already are.
#[cfg(test)]
fn field_type(descriptor: &[u8]) -> Option<String> {
    crate::declaration::field_type(descriptor)
}

/// Adapt the physical member names to Java's shared marker spelling.
fn label(item: &MethodItem) -> String {
    crate::class_unit::channels::source_proof::member_label(&item.name, &item.descriptor)
}

/// One member's declaration as this presentation spells it, with the marker its spelling needs.
///
/// The request's own orchestration reads this value: it spells a member *before* deciding whether to
/// run a recovery for it ([`spellable_descriptor`]), so a member whose declaration cannot be written is never
/// given a run that could not be placed anywhere.
pub struct Spelled {
    /// The declaration, without a terminating `;` and without an opening brace. `None` exactly when
    /// the member's raw descriptor is not one this presentation can read as the descriptor of its
    /// kind.
    pub declaration: Option<String>,
    /// The marker the spelling itself needs: an alias for a name Java cannot spell, or the statement
    /// that no declaration could be written at all. `None` when the declaration is faithful.
    pub marker: Option<String>,
    pub annotations: MemberAnnotationUses,
    pub parameter_annotations: ParameterAnnotationUses,
    pub type_annotations: TypeAnnotationUses,
}

/// Whether one member's own attribute table declares an attribute of this name.
///
/// The name is compared against the shell's own raw bytes, which is what the class file states; the
/// attributes this presentation reads are the declaration attributes whose content it spells
/// (`ConstantValue`, `Exceptions`, `AnnotationDefault`).
fn declares_attribute(member: &MemberHeader, name: &[u8]) -> bool {
    member
        .attributes
        .iter()
        .any(|shell| shell.name.raw().0.as_slice() == name)
}

/// The attribute shells of one member whose own name is this one, in table order.
fn attribute_shells(member: &MemberHeader, name: &[u8]) -> Vec<AttributeShell> {
    member
        .attributes
        .iter()
        .filter(|shell| shell.name.raw().0.as_slice() == name)
        .cloned()
        .collect()
}

/// Whether one member's own declaration annotation table has a content shell to read.
pub fn declares_member_annotations(member: &MemberHeader) -> bool {
    member.attributes.iter().any(|shell| {
        matches!(
            shell.name.raw().0.as_slice(),
            b"RuntimeVisibleAnnotations"
                | b"RuntimeInvisibleAnnotations"
                | b"RuntimeVisibleTypeAnnotations"
                | b"RuntimeInvisibleTypeAnnotations"
        )
    })
}

/// Whether one method's own parameter annotation table has a content shell to read.
pub fn declares_parameter_annotations(member: &MemberHeader) -> bool {
    member.attributes.iter().any(|shell| {
        matches!(
            shell.name.raw().0.as_slice(),
            b"RuntimeVisibleParameterAnnotations" | b"RuntimeInvisibleParameterAnnotations"
        )
    })
}

/// Reads only the member's declaration, parameter and type-annotation attributes, preserving every
/// shell even when its contents stop. Invalid content is local to its own shell; a budget refusal or
/// cancellation stops before any later shell is read.
pub fn declared_member_annotations(
    bytes: &[u8],
    member: &MemberHeader,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> MemberAnnotationRead {
    let mut facts = MemberAnnotationFacts::default();
    let mut errors = Vec::new();
    let shells = member
        .attributes
        .iter()
        .filter(|shell| {
            matches!(
                shell.name.raw().0.as_slice(),
                b"RuntimeVisibleAnnotations"
                    | b"RuntimeInvisibleAnnotations"
                    | b"RuntimeVisibleParameterAnnotations"
                    | b"RuntimeInvisibleParameterAnnotations"
                    | b"RuntimeVisibleTypeAnnotations"
                    | b"RuntimeInvisibleTypeAnnotations"
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    // Attribute names are unique within their owning table. Treat repeated shells as one local
    // structural refusal while leaving other, independent annotation attributes readable.
    let mut counts = std::collections::BTreeMap::<Vec<u8>, usize>::new();
    for shell in &shells {
        *counts.entry(shell.name.raw().0.clone()).or_default() += 1;
    }
    let mut duplicate_errors = std::collections::BTreeSet::<Vec<u8>>::new();
    let mut stopped = false;
    for (index, shell) in shells.iter().enumerate() {
        let name = shell.name.raw().0.as_slice();
        let parameter = matches!(
            name,
            b"RuntimeVisibleParameterAnnotations" | b"RuntimeInvisibleParameterAnnotations"
        );
        let type_annotation = matches!(
            name,
            b"RuntimeVisibleTypeAnnotations" | b"RuntimeInvisibleTypeAnnotations"
        );
        let duplicate = counts.get(name).copied().unwrap_or_default() > 1;
        if stopped || duplicate {
            let reason = if stopped {
                "annotation content read stopped before this attribute".to_owned()
            } else {
                let error = Error::invalid_input(
                    "classfile_duplicate_attribute",
                    format!(
                        "member declares more than one {} attribute",
                        String::from_utf8_lossy(name)
                    ),
                );
                if duplicate_errors.insert(name.to_vec()) {
                    errors.push(error.clone());
                }
                error.to_string()
            };
            push_unread_annotation_shell(
                &mut facts,
                shell.clone(),
                parameter,
                type_annotation,
                reason,
            );
            continue;
        }
        let parsed = attribute_facts(bytes, std::slice::from_ref(shell), pool, budget);
        match parsed {
            Ok(parsed) => push_parsed_annotation_shell(&mut facts, shell.clone(), &parsed),
            Err(error) => {
                push_unread_annotation_shell(
                    &mut facts,
                    shell.clone(),
                    parameter,
                    type_annotation,
                    format!("annotation attribute read stopped: {error}"),
                );
                let ends = matches!(
                    error,
                    Error::BudgetExceeded { .. } | Error::Cancelled { .. }
                );
                errors.push(error);
                stopped = ends;
            }
        }
        if stopped {
            for pending in &shells[index + 1..] {
                let pending_name = pending.name.raw().0.as_slice();
                let parameter = matches!(
                    pending_name,
                    b"RuntimeVisibleParameterAnnotations" | b"RuntimeInvisibleParameterAnnotations"
                );
                let type_annotation = matches!(
                    pending_name,
                    b"RuntimeVisibleTypeAnnotations" | b"RuntimeInvisibleTypeAnnotations"
                );
                push_unread_annotation_shell(
                    &mut facts,
                    pending.clone(),
                    parameter,
                    type_annotation,
                    "annotation content read stopped before this attribute".to_owned(),
                );
            }
            break;
        }
    }
    MemberAnnotationRead { facts, errors }
}

fn push_parsed_annotation_shell(
    facts: &mut MemberAnnotationFacts,
    shell: AttributeShell,
    parsed: &jarde_reader::classfile::AttributeFacts,
) {
    match shell.name.raw().0.as_slice() {
        b"RuntimeVisibleAnnotations" => {
            facts
                .declaration
                .attributes
                .push(MemberAnnotationAttribute {
                    attribute: shell,
                    annotations: parsed.runtime_visible_annotations.clone(),
                })
        }
        b"RuntimeInvisibleAnnotations" => {
            facts
                .declaration
                .attributes
                .push(MemberAnnotationAttribute {
                    attribute: shell,
                    annotations: parsed.runtime_invisible_annotations.clone(),
                })
        }
        b"RuntimeVisibleParameterAnnotations" => {
            let parsed = parsed.runtime_visible_parameter_annotations.as_ref();
            facts
                .parameters
                .attributes
                .push(ParameterAnnotationAttribute {
                    attribute: shell,
                    parameter_count: parsed.map(|annotations| annotations.parameter_count),
                    parameters: parsed
                        .map_or_else(Vec::new, |annotations| annotations.parameters.clone()),
                });
        }
        b"RuntimeInvisibleParameterAnnotations" => {
            let parsed = parsed.runtime_invisible_parameter_annotations.as_ref();
            facts
                .parameters
                .attributes
                .push(ParameterAnnotationAttribute {
                    attribute: shell,
                    parameter_count: parsed.map(|annotations| annotations.parameter_count),
                    parameters: parsed
                        .map_or_else(Vec::new, |annotations| annotations.parameters.clone()),
                });
        }
        b"RuntimeVisibleTypeAnnotations" | b"RuntimeInvisibleTypeAnnotations" => {
            let annotations = if shell.name.raw().0 == b"RuntimeVisibleTypeAnnotations" {
                &parsed.runtime_visible_type_annotations
            } else {
                &parsed.runtime_invisible_type_annotations
            };
            facts.type_uses.attributes.push(TypeAnnotationAttribute {
                attribute: shell,
                annotations: annotations.iter().map(unspelled_type_annotation).collect(),
            });
        }
        _ => unreachable!("only member annotation attributes are passed"),
    }
}

fn push_unread_annotation_shell(
    facts: &mut MemberAnnotationFacts,
    shell: AttributeShell,
    parameter: bool,
    type_annotation: bool,
    reason: String,
) {
    if type_annotation {
        facts.type_uses.attributes.push(TypeAnnotationAttribute {
            attribute: shell,
            annotations: Vec::new(),
        });
        facts.type_uses.refusals.push(reason);
    } else if parameter {
        facts
            .parameters
            .attributes
            .push(ParameterAnnotationAttribute {
                attribute: shell,
                parameter_count: None,
                parameters: Vec::new(),
            });
        facts.parameters.refusals.push(reason);
    } else {
        facts
            .declaration
            .attributes
            .push(MemberAnnotationAttribute {
                attribute: shell,
                annotations: Vec::new(),
            });
        facts.declaration.refusals.push(reason);
    }
}

fn unspelled_type_annotation(fact: &TypeAnnotationFacts) -> TypeAnnotationUse {
    TypeAnnotationUse {
        target_type: fact.target_type,
        target_info: fact.target_info.clone(),
        type_path: fact.type_path.clone(),
        annotation: fact.annotation.clone(),
        spelling: None,
        refusal: None,
    }
}

/// Whether one member's own attribute table declares an `AnnotationDefault` attribute (JVMS 4.7.22).
///
/// This is the one predicate behind the two decisions the class-source orchestration makes about that
/// attribute: whether the class's constant pool has to be resolved at all (a class none of whose
/// members declares one spells no `default` and reads no pool for it), and whether this member has an
/// attribute to read.
pub fn declares_annotation_default(member: &MemberHeader) -> bool {
    declares_attribute(member, b"AnnotationDefault")
}

/// Whether one member's own attribute table declares an `Exceptions` attribute (JVMS 4.7.4).
///
/// It is [`declares_annotation_default`]'s own rule for that attribute: the pool a member's
/// `throws` clause is spelled from is resolved only when some member really declares one, and a
/// member that declares none has nothing to read.
pub fn declares_exceptions(member: &MemberHeader) -> bool {
    declares_attribute(member, b"Exceptions")
}

pub fn declares_signature(member: &MemberHeader) -> bool {
    declares_attribute(member, b"Signature")
}

/// Whether one field's own attribute table declares a `ConstantValue` attribute (JVMS 4.7.2).
pub fn declares_constant_value(field: &MemberHeader) -> bool {
    declares_attribute(field, b"ConstantValue")
}

/// The raw value one member's own `AnnotationDefault` attribute states (JVMS 4.7.22),
/// or `None` when the attribute is absent. Java literal resolution belongs to the caller
/// supplying this source unit's naming facts.
///
/// The read is [`attribute_facts`] over this member's own `AnnotationDefault` shell(s) — the reader's
/// one parser for that attribute, and only those shells are handed over, so the `attribute_bytes`
/// charge is exactly this attribute's — and nothing here reads a body, a use site or another member:
/// the declaration default is the value the member's own attribute declares.
///
/// `None` means that the member has no attribute. A present raw value crosses the Java
/// literal gate with this source unit's naming facts before publication. The caller isolates
/// local refusals and propagates budget/cancellation as shared request stops.
pub fn declared_annotation_default(
    bytes: &[u8],
    member: &MemberHeader,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<Option<ElementValueFacts>> {
    if !declares_annotation_default(member) {
        return Ok(None);
    }
    let shells = attribute_shells(member, b"AnnotationDefault");
    let value = attribute_facts(bytes, &shells, pool, budget)?
        .annotation_default
        .ok_or_else(|| {
            Error::invalid_input(
                "classfile_invalid_attribute_content",
                "declared AnnotationDefault has no decoded value",
            )
        })?;
    Ok(Some(value))
}

/// The declaration facts one member's own attribute table states, as its declaration writes them.
///
/// `Exceptions` is read once from this member's own shells, in attribute order. Its raw names
/// prove a generic `Signature`'s optional throws suffix; its source spellings keep the same
/// declaration clause before and after the member's recovery run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberAttributes {
    /// The member's own `AnnotationDefault` (JVMS 4.7.22), when it declares one this presentation
    /// declares, kept raw until the source unit supplies its naming context.
    pub default: Option<ElementValueFacts>,
    /// The exception types the member's own `Exceptions` attribute (JVMS 4.7.4) states, in the
    /// attribute's own order; empty when the member declares none.
    pub throws: Vec<String>,
    /// The same physical exception names before source spelling, for signature erasure proof.
    pub throws_raw: Vec<Vec<u8>>,
    /// A complete descriptor-to-slot projection of this member's parameter attribute.
    pub parameters: Option<Vec<ProvedMethodParameter>>,
}

fn prove_method_parameters(
    entries: &[jarde_reader::classfile::MethodParameterFacts],
    descriptor: &[u8],
    flags: u16,
) -> Option<Vec<ProvedMethodParameter>> {
    let signature = method_descriptor(descriptor, is_static(flags), flags & ACC_VARARGS != 0)?;
    if entries.len() != signature.parameters.len() || flags & (0x1000 | 0x0040) != 0 {
        return None;
    }
    // Metadata proves parameter slots and flags. Source spelling belongs to the shared NameTable,
    // including keywords, supplementary names, and collisions with the wide-slot fallback names.
    entries
        .iter()
        .zip(signature.parameters.iter())
        .map(|(entry, (_, slot))| {
            if entry.access_flags & (0x1000 | 0x8000) != 0 {
                return None;
            }
            let raw = entry.name.as_ref()?;
            jarde_reader::model::JvmString::from_mutf8(raw.0.clone())?;
            Some(ProvedMethodParameter {
                slot: *slot,
                name: raw.clone(),
                is_final: entry.access_flags & ACC_FINAL != 0,
            })
        })
        .collect()
}

/// The declaration facts one member's own attribute table states (JVMS 4.7.4, 4.7.22).
///
/// A member that declares neither attribute is read by neither reader (both answer from the shells
/// the member really has), and an `Err` is the first read that failed: a member whose own attributes
/// cannot be read has no declaration this presentation can state faithfully, which is the caller's
/// own decision to make — see [`declared_annotation_default`].
pub fn declared_member_attributes(
    bytes: &[u8],
    member: &MemberHeader,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<MemberAttributes> {
    let default = declared_annotation_default(bytes, member, pool, budget)?;
    let throws_raw = if declares_exceptions(member) {
        attribute_facts(
            bytes,
            &attribute_shells(member, b"Exceptions"),
            pool,
            budget,
        )?
        .exceptions
        .iter()
        .map(|name| name.0.clone())
        .collect()
    } else {
        Vec::new()
    };
    let parameters = if member
        .attributes
        .iter()
        .any(|attribute| attribute.name.raw().0 == b"MethodParameters")
    {
        let entries = attribute_facts(
            bytes,
            &attribute_shells(member, b"MethodParameters"),
            pool,
            budget,
        )?
        .method_parameters;
        if let Some(entries) = entries {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(member.descriptor.raw().0.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(
                        u64::try_from(entries.len())
                            .unwrap_or(u64::MAX)
                            .saturating_mul(4),
                    ),
            )?;
            prove_method_parameters(&entries, &member.descriptor.raw().0, member.access_flags)
        } else {
            None
        }
    } else {
        None
    };
    Ok(MemberAttributes {
        default,
        throws: throws_raw
            .iter()
            .map(|name| class_name(name))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                Error::unsupported(
                    "class_source_name_unspellable",
                    "exception type has no faithful Java source name",
                )
            })?,
        throws_raw,
        parameters,
    })
}

/// Shared class-level facts used while evaluating and projecting member `Signature` attributes.
#[derive(Clone, Copy)]
pub struct ClassSignatureOwnerContext<'a> {
    pub bytes: &'a [u8],
    pub pool: &'a [CpEntryFacts],
    pub class_internal: &'a [u8],
    pub class_flags: u16,
    pub class_superclass: Option<&'a [u8]>,
    pub class_interfaces: &'a [Vec<u8>],
    pub class_scope: &'a [TypeParameterErasure],
}

/// Select only the two exact Java 8 functional targets whose source spelling this slice proves.
/// Parsing and erasure use the same path as final declaration projection; this is only a target
/// hypothesis until the direct Code, bootstrap, Program and SSA are checked in the same run.
pub(crate) fn typed_functional_signature_target(
    member: &MemberHeader,
    attributes: &MemberAttributes,
    owner: ClassSignatureOwnerContext<'_>,
    class_signature_present: bool,
    budget: &mut Budget,
) -> Result<Option<TypedFunctionalKind>> {
    let ClassSignatureOwnerContext {
        bytes,
        pool,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
    } = owner;
    let shells = attribute_shells(member, b"Signature");
    if shells.len() != 1
        || class_internal.contains(&b'$')
        || class_flags & (ACC_INTERFACE | ACC_ENUM | ACC_ANNOTATION) != 0
        || class_superclass != Some(b"java/lang/Object".as_slice())
        || !class_interfaces.is_empty()
        || !class_scope.is_empty()
        || class_signature_present
        || !attributes.throws_raw.is_empty()
        || member.descriptor.raw().0.as_slice() != b"()Ljava/util/function/Function;"
            && member.descriptor.raw().0.as_slice() != b"()Ljava/util/function/Supplier;"
    {
        return Ok(None);
    }
    let raw = attribute_facts(bytes, &shells, pool, budget)?
        .signature
        .ok_or_else(|| {
            Error::invalid_input(
                "jvm_signature_missing",
                "Signature attribute did not resolve",
            )
        })?
        .0;
    let parsed = parse_method_signature(&raw, budget)?;
    if !parsed.type_parameters.is_empty()
        || !parsed.parameters.is_empty()
        || !parsed.throws.is_empty()
    {
        return Ok(None);
    }
    prove_method_signature_erasure_with_class_scope(
        &parsed,
        &member.descriptor.raw().0,
        &attributes.throws_raw,
        class_scope,
        budget,
    )?;
    Ok(match raw.as_slice() {
        b"()Ljava/util/function/Function<Ljava/lang/String;Ljava/lang/Integer;>;" => {
            Some(TypedFunctionalKind::FunctionStringInteger)
        }
        b"()Ljava/util/function/Supplier<Ljava/lang/String;>;" => {
            Some(TypedFunctionalKind::SupplierString)
        }
        _ => None,
    })
}

/// The class-level state of one member's same-class binding question, as the assembly drives it.
///
/// The ordinary projection path no longer treats a same-class constant-pool entry as a refusal on
/// its own: the entry is a candidate fact, and the decision belongs to the use-site inventory the
/// class-level assembly collects over this class's own decoded bodies. [`Self::Pending`] is what
/// the member loop passes — a member whose pool holds a naming entry is held back unpublished until
/// the inventory is complete — and the commit phase passes the proof outcome for every held member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SameClassBinding {
    /// The use-site inventory of this presentation is still being collected: hold the candidate.
    Pending,
    /// Every actual same-class use site of the member is proved to keep binding its physical
    /// target, and no unreadable reference source names it.
    Proven,
    /// Every non-overload binding fact is closed, but an actual same-arity source overload call
    /// still needs the generic-call component's complete staged overload proof before commit.
    OverloadPending,
    /// A use site, a competing same-name declaration, or a reference source is not proved; the
    /// member keeps its erased declaration and the existing refusal.
    Unproved,
}

/// One same-class generic caller dependency. Indices are physical method-table positions, never
/// names or erased descriptors: overloads and method/class binders remain distinct.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericCallDependency {
    pub caller: usize,
    pub callee: usize,
}

/// A connected set of candidate declarations that must stage or roll back together. `order` is
/// callee-first; a cyclic component has no safe order and is rejected without retrying inference.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenericCallComponent {
    pub members: Vec<usize>,
    pub order: Option<Vec<usize>>,
}

// ---------------------------------------------------------------------------------------------
// Closed same-class overload proof for a source cast at a generic call site
// ---------------------------------------------------------------------------------------------

/// Split generic candidates into undirected dependency components and topologically order each
/// acyclic component with callees before callers. This is a bounded DAG pass, not a type fixpoint:
/// candidates outside a dependency component remain independent and can still publish.
pub fn generic_call_components(
    candidates: &[usize],
    dependencies: &[GenericCallDependency],
    budget: &mut Budget,
) -> Result<Vec<GenericCallComponent>> {
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(candidates.len().saturating_add(dependencies.len())).unwrap_or(u64::MAX),
    )?;
    let mut candidate_set = std::collections::BTreeSet::new();
    for candidate in candidates {
        budget.poll()?;
        if !candidate_set.insert(*candidate) {
            return Err(Error::invalid_input(
                "generic_call_candidate_duplicate",
                "one physical method was staged more than once",
            ));
        }
    }
    let mut adjacency = std::collections::BTreeMap::<usize, Vec<usize>>::new();
    let mut callee_dependencies = std::collections::BTreeMap::<usize, Vec<usize>>::new();
    for candidate in &candidate_set {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        adjacency.entry(*candidate).or_default();
        callee_dependencies.entry(*candidate).or_default();
    }
    for edge in dependencies {
        budget.poll()?;
        if !candidate_set.contains(&edge.caller) || !candidate_set.contains(&edge.callee) {
            continue;
        }
        adjacency.entry(edge.caller).or_default().push(edge.callee);
        adjacency.entry(edge.callee).or_default().push(edge.caller);
        callee_dependencies
            .entry(edge.caller)
            .or_default()
            .push(edge.callee);
    }
    for neighbors in adjacency.values_mut() {
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(neighbors.len()).unwrap_or(u64::MAX),
        )?;
        neighbors.sort_unstable();
        neighbors.dedup();
    }
    for dependencies in callee_dependencies.values_mut() {
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(dependencies.len()).unwrap_or(u64::MAX),
        )?;
        dependencies.sort_unstable();
        dependencies.dedup();
    }

    let mut remaining = candidate_set;
    let mut components = Vec::new();
    while let Some(start) = remaining.first().copied() {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let mut pending = vec![start];
        let mut members = Vec::new();
        remaining.remove(&start);
        while let Some(member) = pending.pop() {
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            members.push(member);
            if let Some(neighbors) = adjacency.get(&member) {
                for neighbor in neighbors {
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if remaining.remove(neighbor) {
                        pending.push(*neighbor);
                    }
                }
            }
        }
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(members.len()).unwrap_or(u64::MAX),
        )?;
        members.sort_unstable();

        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(members.len()).unwrap_or(u64::MAX),
        )?;
        let mut indegree = std::collections::BTreeMap::new();
        let member_set: std::collections::BTreeSet<_> = members.iter().copied().collect();
        for member in &members {
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            let mut count = 0usize;
            for callee in callee_dependencies.get(member).into_iter().flatten() {
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                if member_set.contains(callee) {
                    count += 1;
                }
            }
            indegree.insert(*member, count);
        }
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(indegree.len()).unwrap_or(u64::MAX),
        )?;
        let mut ready: std::collections::BTreeSet<usize> = indegree
            .iter()
            .filter_map(|(member, count)| (*count == 0).then_some(*member))
            .collect();
        let mut order = Vec::with_capacity(members.len());
        while let Some(callee) = ready.pop_first() {
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            order.push(callee);
            for caller in adjacency.get(&callee).into_iter().flatten() {
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                let depends_on = callee_dependencies
                    .get(caller)
                    .is_some_and(|callees| callees.binary_search(&callee).is_ok());
                if !depends_on {
                    continue;
                }
                let Some(count) = indegree.get_mut(caller) else {
                    continue;
                };
                *count = count.saturating_sub(1);
                if *count == 0 {
                    ready.insert(*caller);
                }
            }
        }
        let order = (order.len() == members.len()).then_some(order);
        components.push(GenericCallComponent { members, order });
    }
    Ok(components)
}

/// Find a same-class constructor call whose receiver is this object's uninitialized `this`, or
/// whose receiver identity the same-run SSA could not establish. The source argument adaptation of
/// that delegation is outside the class-scope constructor proof, so either result blocks that
/// constructor's projected header. A `new` allocation is positively classified and remains safe.
pub fn unproved_same_class_this_delegate_bci(
    class_internal: &[u8],
    member: &MemberHeader,
    facts: &SameClassUseFacts,
    budget: &mut Budget,
) -> Result<Option<u32>> {
    if member.name.raw().0 != b"<init>" {
        return Ok(None);
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(facts.invokes.len()).unwrap_or(u64::MAX),
    )?;
    for use_site in facts.invokes {
        budget.poll()?;
        if use_site.owner != class_internal
            || use_site.name != b"<init>"
            || use_site.descriptor != member.descriptor.raw().0
        {
            continue;
        }
        match use_site.constructor_receiver {
            Some(SameClassConstructorReceiver::UninitializedThis)
            | Some(SameClassConstructorReceiver::Unknown)
            | None => return Ok(Some(use_site.bci)),
            Some(SameClassConstructorReceiver::NewObject) => {}
        }
    }
    Ok(None)
}

/// The number of parameters one method descriptor declares.
fn descriptor_parameter_count(descriptor: &[u8]) -> Option<usize> {
    method_descriptor(descriptor, false, false).map(|signature| signature.parameters.len())
}

/// Prove one held generic method candidate's same-class binding from the completed inventory.
///
/// The proof is deliberately bounded to what the selected class alone can close: the class's own
/// physical parent is `java/lang/Object` and it implements no interfaces (no external same-name
/// candidate can compete), the name is not one of `Object`'s own instance methods, and every
/// same-name declaration is represented uniquely and can be named in source. With no same-arity
/// sibling, the physical descriptor closes binding directly. A real invoke to any member of the
/// closed same-arity set yields [`SameClassBinding::OverloadPending`], including for a generic
/// sibling that has no direct incoming invoke of its own; only the complete staged overload proof
/// may promote it before the component commits. Variable-arity/bridge members, unexplained sites,
/// non-body references, or incomplete inventories remain refused.
pub fn prove_same_class_method_binding(
    class_internal: &[u8],
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    method_headers: &[MemberHeader],
    member_index: usize,
    facts: &SameClassUseFacts,
    budget: &mut Budget,
) -> Result<SameClassBinding> {
    budget.poll()?;
    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(method_headers.len()).unwrap_or(u64::MAX),
    )?;
    let Some(member) = method_headers.get(member_index) else {
        return Ok(SameClassBinding::Unproved);
    };
    let name = member.name.raw().0.as_slice();
    let descriptor = member.descriptor.raw().0.as_slice();
    // The visible candidate set closes only over the selected class and the platform root.
    if class_superclass != Some(b"java/lang/Object".as_slice())
        || !class_interfaces.is_empty()
        || is_object_instance_method_name(name)
    {
        return Ok(SameClassBinding::Unproved);
    }
    if name != b"<init>" && source_identifier(name).is_none() {
        return Ok(SameClassBinding::Unproved);
    }
    if !facts.complete {
        return Ok(SameClassBinding::Unproved);
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(method_headers.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(u64::try_from(method_headers.len()).unwrap_or(u64::MAX)),
    )?;

    // A source overload set cannot contain bytecode-only bridge/synthetic declarations or
    // variable-arity members: either can affect applicability without a source declaration that
    // the final staged set can faithfully represent. Also require every descriptor to be valid
    // and unique, so an invoke can be joined to exactly one physical header.
    let mut overload_competition = false;
    let arity = descriptor_parameter_count(descriptor);
    for (index, sibling) in method_headers.iter().enumerate() {
        budget.poll()?;
        if sibling.name.raw().0.as_slice() != name {
            continue;
        }
        let sibling_descriptor = sibling.descriptor.raw().0.as_slice();
        if sibling.access_flags & (ACC_VARARGS | 0x0040 | 0x1000) != 0
            || descriptor_parameter_count(sibling_descriptor).is_none()
        {
            return Ok(SameClassBinding::Unproved);
        }
        if method_headers[..index].iter().any(|prior| {
            prior.name.raw().0.as_slice() == name
                && prior.descriptor.raw().0.as_slice() == sibling_descriptor
        }) {
            return Ok(SameClassBinding::Unproved);
        }
        if index != member_index && descriptor_parameter_count(sibling_descriptor) == arity {
            overload_competition = true;
        }
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(facts.invokes.len() + facts.member_refs.len())
            .unwrap_or(u64::MAX)
            .saturating_add(
                u64::try_from(facts.invokes.len())
                    .unwrap_or(u64::MAX)
                    .saturating_mul(u64::try_from(method_headers.len()).unwrap_or(u64::MAX)),
            )
            .saturating_add(
                u64::try_from(facts.member_refs.len())
                    .unwrap_or(u64::MAX)
                    .saturating_mul(u64::try_from(method_headers.len()).unwrap_or(u64::MAX)),
            ),
    )?;
    budget.poll()?;
    let mut same_arity_invokes = 0usize;
    for use_site in facts.invokes {
        budget.poll()?;
        if use_site.name != name {
            continue;
        }
        if use_site.owner != class_internal {
            if overload_competition {
                return Ok(SameClassBinding::Unproved);
            }
            continue;
        }
        let mut matched = method_headers.iter().filter(|header| {
            header.name.raw().0.as_slice() == name
                && header.descriptor.raw().0.as_slice() == use_site.descriptor
        });
        let Some(target_header) = matched.next() else {
            return Ok(SameClassBinding::Unproved);
        };
        if matched.next().is_some() {
            return Ok(SameClassBinding::Unproved);
        }
        let opcode_matches = if is_static(target_header.access_flags) {
            use_site.opcode == 0xb8
        } else {
            matches!(use_site.opcode, 0xb6 | 0xb7)
        };
        if !opcode_matches {
            return Ok(SameClassBinding::Unproved);
        }
        if descriptor_parameter_count(use_site.descriptor.as_slice()) == arity {
            same_arity_invokes = same_arity_invokes.saturating_add(1);
        }
    }
    for reference in facts.member_refs {
        budget.poll()?;
        if !reference.method || reference.name != name {
            continue;
        }
        if reference.owner != class_internal {
            if overload_competition {
                return Ok(SameClassBinding::Unproved);
            }
            continue;
        }
        let mut matched = method_headers.iter().filter(|header| {
            header.name.raw().0.as_slice() == name
                && header.descriptor.raw().0.as_slice() == reference.descriptor
        });
        if matched.next().is_none() || matched.next().is_some() {
            return Ok(SameClassBinding::Unproved);
        }
        // Method handles/bootstrap references are not an invoke site whose source overload can
        // be checked by the generic-call transaction.
        return Ok(SameClassBinding::Unproved);
    }
    if overload_competition {
        return Ok(if same_arity_invokes > 0 {
            SameClassBinding::OverloadPending
        } else {
            SameClassBinding::Unproved
        });
    }
    Ok(SameClassBinding::Proven)
}

/// Prove one held field `Signature` candidate's same-class binding from the completed inventory.
///
/// Fields do not overload, so the binding itself is the owner/name/descriptor identity every
/// access site states; what needs proof is that the *source* keeps working: a field the projected
/// type would make unspellable at one of its own read sites (the loaded value selecting members,
/// flowing into a local, or entering a functional position) stays on its physical descriptor. A
/// same-name sibling field — legal bytes but no Java source spelling — and any unreadable or
/// non-body source naming the field keep the existing refusal.
pub fn prove_same_class_field_binding(
    class_internal: &[u8],
    field_headers: &[MemberHeader],
    member_index: usize,
    facts: &SameClassUseFacts,
    budget: &mut Budget,
) -> Result<SameClassBinding> {
    budget.poll()?;
    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
    let member = &field_headers[member_index];
    let name = member.name.raw().0.as_slice();
    let descriptor = member.descriptor.raw().0.as_slice();
    for (index, sibling) in field_headers.iter().enumerate() {
        if index == member_index || sibling.name.raw().0.as_slice() != name {
            continue;
        }
        // Two same-name fields have one source spelling between them at best; the bytes may be
        // legal but the projection cannot claim a binding it cannot even name.
        return Ok(SameClassBinding::Unproved);
    }
    if !facts.complete {
        return Ok(SameClassBinding::Unproved);
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(facts.field_uses.len() + facts.member_refs.len()).unwrap_or(u64::MAX),
    )?;
    budget.poll()?;
    for use_site in facts.field_uses {
        if use_site.owner != class_internal || use_site.name != name {
            continue;
        }
        if use_site.descriptor != descriptor {
            return Ok(SameClassBinding::Unproved);
        }
        if use_site.read_expressible == Some(false) {
            return Ok(SameClassBinding::Unproved);
        }
    }
    for reference in facts.member_refs {
        if !reference.method
            && reference.owner == class_internal
            && reference.name == name
            && reference.descriptor == descriptor
        {
            return Ok(SameClassBinding::Unproved);
        }
    }
    Ok(SameClassBinding::Proven)
}

/// The same-class field sites, with their callers and BCIs, for a proven field's source note.
pub fn same_class_field_use_note(
    facts: &SameClassUseFacts,
    name: &[u8],
    budget: &mut Budget,
) -> Result<String> {
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(facts.field_uses.len()).unwrap_or(u64::MAX),
    )?;
    let mut sites = Vec::new();
    for use_site in facts.field_uses {
        budget.poll()?;
        if use_site.name == name && sites.len() < 4 {
            sites.push(format!("{}@{}", use_site.caller, use_site.bci));
        }
    }
    if sites.is_empty() {
        return Ok("no consumed same-class entry".to_owned());
    }
    Ok(format!("same-class uses at {}", sites.join(", ")))
}

pub use crate::class_unit::channels::generic_decl::charge_signature_type_proof;

fn charge_field_write_source_proof(
    source: &SameClassFieldWriteSource,
    target: &SignatureType,
    class_scope: &[TypeParameterErasure],
    methods: &[SameClassPublishedMethodParameters],
    budget: &mut Budget,
) -> Result<()> {
    let target_variables = charge_signature_type_proof(target, budget)?;
    match source {
        SameClassFieldWriteSource::Null => {
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        }
        SameClassFieldWriteSource::StringConstant { .. } => {
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        }
        SameClassFieldWriteSource::RawAllocation { owner } => {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(owner.len()).unwrap_or(u64::MAX),
            )?;
        }
        SameClassFieldWriteSource::Parameter { method, slot } => {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(methods.len()).unwrap_or(u64::MAX),
            )?;
            budget.poll()?;
            let Some(method) = methods.iter().find(|candidate| candidate.method == *method) else {
                return Ok(());
            };
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(method.parameter_slots.len()).unwrap_or(u64::MAX),
            )?;
            budget.poll()?;
            if let Some(position) = method
                .parameter_slots
                .iter()
                .position(|candidate| candidate == slot)
            {
                if let Some(source) = method
                    .generic_parameters
                    .as_ref()
                    .and_then(|parameters| parameters.get(position))
                {
                    if let Some(descriptor) = method.descriptor_parameters.get(position) {
                        budget.charge(
                            CountedBudgetDimension::AnalysisSteps,
                            u64::try_from(descriptor.len()).unwrap_or(u64::MAX),
                        )?;
                    }
                    let source_variables = charge_signature_type_proof(source, budget)?;
                    budget.charge(
                        CountedBudgetDimension::AnalysisSteps,
                        u64::try_from(
                            class_scope
                                .len()
                                .saturating_add(method.method_type_parameters.len()),
                        )
                        .unwrap_or(u64::MAX)
                        .saturating_mul(target_variables.max(source_variables)),
                    )?;
                    if let SignatureType::TypeVariable(name) = source {
                        for parameter in &method.method_type_parameters {
                            budget.poll()?;
                            if parameter.name != *name {
                                continue;
                            }
                            if let Some(bound) = &parameter.class_bound {
                                charge_signature_type_proof(bound, budget)?;
                            }
                            for bound in &parameter.interface_bounds {
                                charge_signature_type_proof(bound, budget)?;
                            }
                        }
                    }
                } else if let Some(descriptor) = method.descriptor_parameters.get(position) {
                    budget.charge(
                        CountedBudgetDimension::AnalysisSteps,
                        u64::try_from(descriptor.len()).unwrap_or(u64::MAX),
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn class_type_arguments_present(ty: &SignatureType) -> bool {
    match ty {
        SignatureType::Array(element) => class_type_arguments_present(element),
        SignatureType::Class(class) => class
            .segments
            .iter()
            .any(|segment| !segment.arguments.is_empty()),
        SignatureType::Base(_) | SignatureType::TypeVariable(_) => false,
    }
}

fn signature_types_same_class_binding(
    left: &SignatureType,
    right: &SignatureType,
    class_scope: &[TypeParameterErasure],
    method_binders: &[jarde_reader::signature::TypeParameter],
) -> bool {
    match (left, right) {
        (SignatureType::Base(left), SignatureType::Base(right)) => left == right,
        (SignatureType::Array(left), SignatureType::Array(right)) => {
            signature_types_same_class_binding(left, right, class_scope, method_binders)
        }
        (SignatureType::TypeVariable(left), SignatureType::TypeVariable(right)) => {
            left == right
                && class_scope_variable(left, class_scope)
                && !method_binders.iter().any(|binder| binder.name == *left)
        }
        (SignatureType::Class(left), SignatureType::Class(right)) => {
            left.segments.len() == right.segments.len()
                && left
                    .segments
                    .iter()
                    .zip(&right.segments)
                    .all(|(left, right)| {
                        left.binary_name == right.binary_name
                            && left.arguments.len() == right.arguments.len()
                            && left
                                .arguments
                                .iter()
                                .zip(&right.arguments)
                                .all(|(left, right)| match (left, right) {
                                    (TypeArgument::Any, TypeArgument::Any) => true,
                                    (TypeArgument::Exact(left), TypeArgument::Exact(right))
                                    | (TypeArgument::Extends(left), TypeArgument::Extends(right))
                                    | (TypeArgument::Super(left), TypeArgument::Super(right)) => {
                                        signature_types_same_class_binding(
                                            left,
                                            right,
                                            class_scope,
                                            method_binders,
                                        )
                                    }
                                    _ => false,
                                })
                    })
        }
        _ => false,
    }
}

fn descriptor_reference_shape(descriptor: &[u8]) -> Option<(u32, Vec<u8>)> {
    let facts = descriptor_facts(descriptor, DescriptorKind::Field).ok()?;
    let component = facts.single()?;
    let Base::Object(name) = component.base() else {
        return None;
    };
    Some((component.dimensions(), name.0.clone()))
}

fn signature_reference_shape(ty: &SignatureType) -> Option<(u32, &[u8])> {
    let mut dimensions = 0_u32;
    let mut base = ty;
    while let SignatureType::Array(element) = base {
        dimensions = dimensions.checked_add(1)?;
        base = element;
    }
    Some((dimensions, signature_class_erasure(base)?))
}

fn signature_raw_reference_matches_descriptor(ty: &SignatureType, descriptor: &[u8]) -> bool {
    if class_type_arguments_present(ty) {
        return false;
    }
    let Some((signature_dimensions, signature_name)) = signature_reference_shape(ty) else {
        return false;
    };
    let Some((descriptor_dimensions, descriptor_name)) = descriptor_reference_shape(descriptor)
    else {
        return false;
    };
    signature_dimensions == descriptor_dimensions && signature_name == descriptor_name
}

fn raw_parameter_assignable(descriptor: &[u8], target: &SignatureType, java_release: u16) -> bool {
    let Some((source_dimensions, source_name)) = descriptor_reference_shape(descriptor) else {
        return false;
    };
    raw_reference_assignable(source_dimensions, &source_name, target, java_release)
}

fn raw_reference_assignable(
    source_dimensions: u32,
    source_name: &[u8],
    target: &SignatureType,
    java_release: u16,
) -> bool {
    let Some((target_dimensions, target_name)) = signature_reference_shape(target) else {
        return false;
    };
    if source_dimensions != target_dimensions {
        return false;
    }
    if source_name == target_name {
        return true;
    }
    let (Ok(source_name), Ok(target_name)) = (
        std::str::from_utf8(source_name),
        std::str::from_utf8(target_name),
    ) else {
        return false;
    };
    let source_name = source_name.replace('/', ".");
    let target_name = target_name.replace('/', ".");
    crate::release_reference_argument_widens(java_release, &source_name, &target_name)
}

fn descriptor_reference_assignable(source: &[u8], target: &[u8], java_release: u16) -> bool {
    if source == target {
        return source
            .first()
            .is_some_and(|byte| *byte == b'L' || *byte == b'[');
    }
    let source_is_reference = source
        .first()
        .is_some_and(|byte| *byte == b'L' || *byte == b'[');
    if source_is_reference && target == b"Ljava/lang/Object;" {
        return true;
    }
    if source.first() == Some(&b'[')
        && matches!(target, b"Ljava/lang/Cloneable;" | b"Ljava/io/Serializable;")
    {
        return true;
    }
    let mut source_component = source;
    let mut target_component = target;
    while source_component.first() == Some(&b'[') && target_component.first() == Some(&b'[') {
        source_component = &source_component[1..];
        target_component = &target_component[1..];
        let source_primitive = source_component.first().is_some_and(|byte| {
            matches!(*byte, b'Z' | b'B' | b'C' | b'S' | b'I' | b'J' | b'F' | b'D')
        });
        let target_primitive = target_component.first().is_some_and(|byte| {
            matches!(*byte, b'Z' | b'B' | b'C' | b'S' | b'I' | b'J' | b'F' | b'D')
        });
        if source_primitive || target_primitive {
            return source_component == target_component;
        }
    }
    match (source_component.first(), target_component.first()) {
        (Some(b'['), Some(b'L')) => matches!(
            target_component,
            b"Ljava/lang/Object;" | b"Ljava/lang/Cloneable;" | b"Ljava/io/Serializable;"
        ),
        (Some(b'L'), Some(b'L')) => {
            let Some((0, source_name)) = descriptor_reference_shape(source_component) else {
                return false;
            };
            let Some((0, target_name)) = descriptor_reference_shape(target_component) else {
                return false;
            };
            target_name == b"java/lang/Object"
                || raw_reference_names_assignable(&source_name, &target_name, java_release)
        }
        _ => false,
    }
}

fn raw_reference_names_assignable(
    source_name: &[u8],
    target_name: &[u8],
    java_release: u16,
) -> bool {
    if source_name == target_name {
        return true;
    }
    let (Ok(source_name), Ok(target_name)) = (
        std::str::from_utf8(source_name),
        std::str::from_utf8(target_name),
    ) else {
        return false;
    };
    let source_name = source_name.replace('/', ".");
    let target_name = target_name.replace('/', ".");
    crate::release_reference_argument_widens(java_release, &source_name, &target_name)
}

fn raw_field_receiver_source(
    use_site: &SameClassFieldUse,
    class_internal: &[u8],
    class_is_generic: bool,
    methods: &[SameClassPublishedMethodParameters],
    budget: &mut Budget,
) -> Result<bool> {
    budget.poll()?;
    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
    if !class_is_generic || use_site.opcode != 0xb5 || use_site.owner != class_internal {
        return Ok(false);
    }
    match use_site.receiver_source.as_ref() {
        Some(SameClassFieldReceiverSource::RawLocal) => Ok(true),
        Some(SameClassFieldReceiverSource::Parameter { slot }) => {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(methods.len()).unwrap_or(u64::MAX),
            )?;
            let mut matching = methods
                .iter()
                .filter(|method| method.method == use_site.physical_method);
            let Some(method) = matching.next() else {
                return Ok(false);
            };
            if matching.next().is_some() {
                return Ok(false);
            }
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(method.parameter_slots.len()).unwrap_or(u64::MAX),
            )?;
            let Some(position) = method
                .parameter_slots
                .iter()
                .position(|parameter_slot| parameter_slot == slot)
            else {
                return Ok(false);
            };
            let Some(descriptor) = method.descriptor_parameters.get(position) else {
                return Ok(false);
            };
            if !descriptor_reference_shape(descriptor)
                .is_some_and(|(dimensions, owner)| dimensions == 0 && owner == class_internal)
            {
                return Ok(false);
            }
            if let Some(parameters) = &method.generic_parameters {
                let Some(source) = parameters.get(position) else {
                    return Ok(false);
                };
                budget.charge(
                    CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(descriptor.len()).unwrap_or(u64::MAX),
                )?;
                Ok(signature_raw_reference_matches_descriptor(
                    source, descriptor,
                ))
            } else {
                Ok(true)
            }
        }
        Some(SameClassFieldReceiverSource::This) | None => Ok(false),
    }
}

fn raw_field_write_source_assignable(
    source: &SameClassFieldWriteSource,
    target_descriptor: &[u8],
    methods: &[SameClassPublishedMethodParameters],
    java_release: u16,
    budget: &mut Budget,
) -> Result<bool> {
    budget.poll()?;
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(target_descriptor.len()).unwrap_or(u64::MAX),
    )?;
    match source {
        SameClassFieldWriteSource::Null => Ok(true),
        SameClassFieldWriteSource::StringConstant { .. } => Ok(false),
        SameClassFieldWriteSource::RawAllocation { owner } => {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(owner.len()).unwrap_or(u64::MAX),
            )?;
            let mut source = Vec::with_capacity(owner.len().saturating_add(2));
            source.push(b'L');
            source.extend_from_slice(owner);
            source.push(b';');
            Ok(descriptor_reference_assignable(
                &source,
                target_descriptor,
                java_release,
            ))
        }
        SameClassFieldWriteSource::Parameter { method, slot } => {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(methods.len()).unwrap_or(u64::MAX),
            )?;
            let mut matching = methods
                .iter()
                .filter(|candidate| candidate.method == *method);
            let Some(method) = matching.next() else {
                return Ok(false);
            };
            if matching.next().is_some() {
                return Ok(false);
            }
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(method.parameter_slots.len()).unwrap_or(u64::MAX),
            )?;
            let Some(position) = method
                .parameter_slots
                .iter()
                .position(|candidate| candidate == slot)
            else {
                return Ok(false);
            };
            let Some(source_descriptor) = method.descriptor_parameters.get(position) else {
                return Ok(false);
            };
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(source_descriptor.len()).unwrap_or(u64::MAX),
            )?;
            Ok(descriptor_reference_assignable(
                source_descriptor,
                target_descriptor,
                java_release,
            ))
        }
    }
}

fn raw_method_type_variable_bound<'a>(
    source: &SignatureType,
    method: &'a SameClassPublishedMethodParameters,
    descriptor: &[u8],
) -> Option<&'a [u8]> {
    let SignatureType::TypeVariable(name) = source else {
        return None;
    };
    let mut parameters = method
        .method_type_parameters
        .iter()
        .filter(|parameter| parameter.name == *name);
    let parameter = parameters.next()?;
    if parameters.next().is_some() || !parameter.interface_bounds.is_empty() {
        return None;
    }
    let Some(SignatureType::Class(bound)) = parameter.class_bound.as_ref() else {
        return None;
    };
    if bound
        .segments
        .iter()
        .any(|segment| !segment.arguments.is_empty())
    {
        return None;
    }
    let bound_name = bound.segments.last()?.binary_name.as_slice();
    let Some((0, descriptor_name)) = descriptor_reference_shape(descriptor) else {
        return None;
    };
    (bound_name == descriptor_name.as_slice()).then_some(bound_name)
}

fn field_write_source_assignable(
    source: &SameClassFieldWriteSource,
    target: &SignatureType,
    class_scope: &[TypeParameterErasure],
    methods: &[SameClassPublishedMethodParameters],
    java_release: u16,
) -> bool {
    match source {
        SameClassFieldWriteSource::Null => true,
        SameClassFieldWriteSource::StringConstant { .. } => false,
        SameClassFieldWriteSource::RawAllocation { owner } => {
            if !matches!(target, SignatureType::Class(_)) || !class_type_arguments_present(target) {
                return false;
            }
            raw_reference_assignable(0, owner, target, java_release)
        }
        SameClassFieldWriteSource::Parameter { method, slot } => {
            let mut matching = methods
                .iter()
                .filter(|candidate| candidate.method == *method);
            let Some(method) = matching.next() else {
                return false;
            };
            if matching.next().is_some() {
                return false;
            }
            let Some(position) = method
                .parameter_slots
                .iter()
                .position(|candidate| candidate == slot)
            else {
                return false;
            };
            if let Some(parameters) = &method.generic_parameters {
                let Some(source) = parameters.get(position) else {
                    return false;
                };
                let Some(descriptor) = method.descriptor_parameters.get(position) else {
                    return false;
                };
                if signature_types_same_class_binding(
                    source,
                    target,
                    class_scope,
                    &method.method_type_parameters,
                ) {
                    return true;
                }
                if let Some(bound) = raw_method_type_variable_bound(source, method, descriptor)
                    && matches!(target, SignatureType::Class(_))
                    && class_type_arguments_present(target)
                {
                    return raw_reference_assignable(0, bound, target, java_release);
                }
                // A published Signature may still state a raw reference parameter, such as the
                // List parameter of an otherwise-generic method. Preserve that source shape as
                // the unchecked assignment it was; List<String> cannot enter this raw path.
                return !class_type_arguments_present(source)
                    && signature_raw_reference_matches_descriptor(source, descriptor)
                    && class_type_arguments_present(target)
                    && raw_parameter_assignable(descriptor, target, java_release);
            }
            method
                .descriptor_parameters
                .get(position)
                .is_some_and(|descriptor| {
                    // A raw reference (including a raw component in an array) can flow to its
                    // parameterized counterpart through Java's existing unchecked assignment.
                    class_type_arguments_present(target)
                        && raw_parameter_assignable(descriptor, target, java_release)
                })
        }
    }
}

fn prove_field_write_source_assignable(
    source: &SameClassFieldWriteSource,
    target: &SignatureType,
    class_scope: &[TypeParameterErasure],
    methods: &[SameClassPublishedMethodParameters],
    java_release: u16,
    budget: &mut Budget,
) -> Result<bool> {
    charge_field_write_source_proof(source, target, class_scope, methods, budget)?;
    budget.poll()?;
    Ok(field_write_source_assignable(
        source,
        target,
        class_scope,
        methods,
        java_release,
    ))
}

/// Whether one member's generic projection settled in this call, or is held for the class-level
/// same-class binding proof. A held candidate publishes nothing yet — no header, no refusal — so
/// the commit phase is the only place a half-decided member could appear, and it publishes whole
/// members through the same path a direct projection uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignatureProjection {
    /// This call decided the member: a header was projected, a refusal was written, or the member
    /// had no `Signature` to project at all.
    Settled,
    /// The member's pool entry names a same-class member and the use-site inventory is still
    /// being collected: the candidate is held back for the class-level proof.
    DeferredSameClass,
}

/// Per-member inputs for projecting a generic method `Signature`.
#[derive(Clone, Copy)]
pub struct MethodSignatureMemberInput<'a> {
    pub member: &'a MemberHeader,
    pub attributes: &'a MemberAttributes,
    pub candidate: Option<&'a GenericReturnCandidate>,
    pub constructor_candidate: Option<&'a GenericConstructorCandidate>,
    pub same_class: SameClassBinding,
    pub unproved_this_delegate_bci: Option<u32>,
}

/// Class-level context for projecting a generic method `Signature`.
#[derive(Clone, Copy)]
pub struct MethodSignatureProjectionContext<'a> {
    pub owner: ClassSignatureOwnerContext<'a>,
    pub physical_fields: &'a [MemberHeader],
    pub class_signature_present: bool,
    pub resolved_inner_classes: &'a [ResolvedInnerClass],
    pub source_target: crate::SourceTarget,
}

/// Decide one generic method-header projection from this member's own Signature, an already
/// published class-variable scope, and a typed return candidate from the same recovery run.
/// Syntax/erasure failures are refusals; budget and cancellation remain operation stops.
/// `disposition` is the caller's local row state: it is read into the overlay and written back
/// from it on every result, so the caller alone owns where the row's disposition lives.
pub fn project_method_signature(
    record: &mut ClassSourceMethod,
    disposition: &mut GenericSignatureDisposition,
    enum_signatures: &mut EnumConstructorSignatures,
    input: MethodSignatureMemberInput<'_>,
    context: MethodSignatureProjectionContext<'_>,
    budget: &mut Budget,
) -> Result<SignatureProjection> {
    let MethodSignatureMemberInput {
        member,
        attributes,
        candidate,
        constructor_candidate,
        same_class,
        unproved_this_delegate_bci,
    } = input;
    let MethodSignatureProjectionContext {
        owner:
            ClassSignatureOwnerContext {
                bytes,
                pool,
                class_internal,
                class_flags,
                class_superclass,
                class_interfaces,
                class_scope,
            },
        physical_fields,
        class_signature_present,
        resolved_inner_classes,
        source_target,
    } = context;
    let shells = attribute_shells(member, b"Signature");
    if shells.is_empty() {
        if class_flags & 0x4000 != 0
            && member.name.raw().0 == b"<init>"
            && member.descriptor.raw().0 == b"(Ljava/lang/String;ILjava/lang/String;)V"
        {
            enum_signatures.record(
                &record.item.identity,
                record.item.index,
                EnumConstructorSignature::recognized(EnumConstructorSourceTail::SingleString),
            );
        }
        return project_member_inner_descriptor_path(record, candidate, budget)
            .map(|()| SignatureProjection::Settled);
    }
    let mut projection = record.take_generic_call_projection_state(*disposition);
    let mut constructor_signature = enum_signatures.of(&record.item.identity, record.item.index);
    let result = project_method_signature_with_state(
        record,
        &mut projection,
        &mut constructor_signature,
        member,
        attributes,
        candidate,
        constructor_candidate,
        physical_fields,
        bytes,
        pool,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
        class_signature_present,
        resolved_inner_classes,
        same_class,
        unproved_this_delegate_bci,
        source_target,
        budget,
    );
    // A stop leaves the previous fact in place; only a settled projection publishes this call's.
    if result.is_ok() {
        enum_signatures.record(
            &record.item.identity,
            record.item.index,
            constructor_signature,
        );
    }
    *disposition = projection.generic_signature;
    record.restore_generic_call_projection_state(projection);
    result
}

/// Refuse a generic declaration whose own type parameter the target cannot name as a type
/// identifier, before any generic source is published. The member keeps its descriptor-spelled
/// declaration and the existing refusal text; Java 7 and 8 declare every such parameter.
fn refuse_undeclarable_type_parameter(
    source_target: crate::SourceTarget,
    type_parameters: &[jarde_reader::signature::TypeParameter],
) -> Result<()> {
    let Some((name, reason)) = type_parameters.iter().find_map(|parameter| {
        crate::declaration::undeclarable_type_identifier(source_target, &parameter.name)
    }) else {
        return Ok(());
    };
    Err(Error::unsupported(
        "method_generic_source_unproved",
        format!(
            "type parameter `{name}` of the member Signature is {reason}, so Java source target {} cannot declare it",
            source_target.java_release()
        ),
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn project_method_signature_with_state(
    record: &ClassSourceMethod,
    projection: &mut GenericCallProjectionState,
    constructor_signature: &mut EnumConstructorSignature,
    member: &MemberHeader,
    attributes: &MemberAttributes,
    candidate: Option<&GenericReturnCandidate>,
    constructor_candidate: Option<&GenericConstructorCandidate>,
    physical_fields: &[MemberHeader],
    bytes: &[u8],
    pool: &[CpEntryFacts],
    class_internal: &[u8],
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    class_scope: &[TypeParameterErasure],
    class_signature_present: bool,
    resolved_inner_classes: &[ResolvedInnerClass],
    same_class: SameClassBinding,
    unproved_this_delegate_bci: Option<u32>,
    source_target: crate::SourceTarget,
    budget: &mut Budget,
) -> Result<SignatureProjection> {
    let shells = attribute_shells(member, b"Signature");
    if shells.is_empty() {
        return Err(Error::unsupported(
            "generic_call_projection_state_requires_signature",
            "a generic-call overlay can only project a member with a Signature attribute",
        ));
    }
    /// The closure's own two answers: a projection to publish, or a same-class entry this call
    /// must hold for the class-level proof.
    enum MethodProjection {
        Deferred,
        Declaration(String, Vec<u8>, &'static str),
    }
    let result = (|| -> Result<MethodProjection> {
        let facts = attribute_facts(bytes, &shells, pool, budget)?;
        let raw = facts
            .signature
            .ok_or_else(|| {
                Error::invalid_input(
                    "jvm_signature_missing",
                    "Signature attribute did not resolve",
                )
            })?
            .0;
        let parsed = parse_method_signature(&raw, budget)?;
        refuse_undeclarable_type_parameter(source_target, &parsed.type_parameters)?;
        let name = &member.name.raw().0;
        *constructor_signature = EnumConstructorSignature::recognized(
            crate::class_unit::channels::source_proof::enum_constructor_source_tail(
                shells.len(),
                name,
                &member.descriptor.raw().0,
                &parsed,
            ),
        );
        let erasure = prove_method_signature_erasure_with_class_scope(
            &parsed,
            &member.descriptor.raw().0,
            &attributes.throws_raw,
            class_scope,
            budget,
        )?;
        let no_body_generic = matches!(record.outcome, ClassSourceOutcome::NoBody)
            && !parsed.type_parameters.is_empty();
        let class_scope_constructor =
            crate::class_unit::channels::generic_decl::class_scope_constructor_is_candidate(
                name,
                &parsed,
                class_signature_present,
                class_scope,
                constructor_candidate,
                projection.same_class_generic_body_proof.as_ref(),
            );
        let generic_constructor =
            name == b"<init>" && (!parsed.type_parameters.is_empty() || class_scope_constructor);
        if no_body_generic {
            prove_no_body_generic_hierarchy(
                record,
                class_internal,
                class_flags,
                class_superclass,
                class_interfaces,
                budget,
            )?;
        }
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(pool.len()).unwrap_or(u64::MAX),
        )?;
        if pool.iter().any(|entry| matches!(&entry.kind,
            CpEntryKind::MethodRef { owner, name: called, .. } | CpEntryKind::InterfaceMethodRef { owner, name: called, .. }
                if owner.0.as_slice() == class_internal && called.0.as_slice() == name.as_slice()
        )) {
            // The pool entry is a candidate fact, not a refusal: the class-level assembly holds
            // this member until its own decoded bodies state which members the entry's sites
            // really target. A proven binding falls through to the same shape proofs as an
            // unreferenced member; anything unproved keeps the existing refusal text.
            match same_class {
                SameClassBinding::Pending => {
                    return Ok(MethodProjection::Deferred);
                }
                SameClassBinding::Proven => {}
                SameClassBinding::OverloadPending => {
                    return Ok(MethodProjection::Deferred);
                }
                SameClassBinding::Unproved => {
                    return Err(Error::unsupported("generic_call_binding_unproved", "a same-class Methodref names this method or an adjacent overload"));
                }
            }
        }
        if class_scope_constructor && let Some(bci) = unproved_this_delegate_bci {
            return Err(Error::unsupported(
                "unproved_this_delegate_call",
                format!(
                    "same-class this-constructor delegation at BCI {bci} has no source argument adaptation proof"
                ),
            ));
        }
        let (declaration, proof) = if generic_constructor {
            generic_constructor_declaration(
                record,
                projection,
                attributes,
                &parsed,
                &erasure.type_parameters,
                constructor_candidate,
                projection.same_class_generic_body_proof.as_ref(),
                physical_fields,
                class_internal,
                class_flags,
                class_superclass,
                class_interfaces,
                class_scope,
                class_signature_present,
                budget,
            )?
        } else if no_body_generic {
            let declaration = no_body_generic_method_declaration(
                record,
                projection,
                attributes,
                &parsed,
                &erasure.type_parameters,
                class_scope,
                budget,
            )?;
            (declaration, "physical no-body declaration proof")
        } else if let Some(declaration) =
            matches!(record.outcome, ClassSourceOutcome::Recovered { .. })
                .then(|| {
                    body_method_local_generic_throws_declaration(
                        record,
                        projection,
                        attributes,
                        &parsed,
                        candidate,
                        class_internal,
                        class_flags,
                        class_superclass,
                        class_interfaces,
                        class_scope,
                        class_signature_present,
                        budget,
                    )
                })
                .flatten()
        {
            (
                declaration?,
                "same-run AST/Code/SSA empty-void and method-local Signature scope/erasure proof",
            )
        } else if let Some(declaration) =
            matches!(record.outcome, ClassSourceOutcome::Recovered { .. })
                .then(|| {
                    generic_null_instance_method_declaration(
                        record,
                        projection,
                        attributes,
                        &parsed,
                        candidate,
                        class_internal,
                        class_flags,
                        class_superclass,
                        class_interfaces,
                        class_scope,
                        class_signature_present,
                        budget,
                    )
                })
                .flatten()
        {
            (
                declaration?,
                "same-run AST/Code/SSA exact null-return and method-local Signature scope/erasure proof",
            )
        } else if let Some(declaration) =
            matches!(record.outcome, ClassSourceOutcome::Recovered { .. })
                .then(|| {
                    generic_void_body_declaration(
                        record,
                        projection,
                        attributes,
                        &parsed,
                        candidate,
                        VoidBodyClassScope {
                            erasures: &erasure.type_parameters,
                            class_internal,
                            resolved_inner_classes,
                        },
                        budget,
                    )
                })
                .flatten()
        {
            (
                declaration?,
                "same-run complete AST/Code/SSA parameter-use and Signature erasure proof",
            )
        } else if let Some(declaration) =
            matches!(record.outcome, ClassSourceOutcome::Recovered { .. })
                .then(|| {
                    static_method_local_generic_throws_declaration(
                        record,
                        projection,
                        attributes,
                        &parsed,
                        candidate,
                        class_internal,
                        class_flags,
                        class_superclass,
                        class_interfaces,
                        class_scope,
                        class_signature_present,
                        budget,
                    )
                })
                .flatten()
        {
            (
                declaration?,
                "same-run AST/SSA direct parameter return and method-local Signature scope/erasure proof",
            )
        } else if parsed.type_parameters.is_empty() {
            ordinary_parameterized_declaration(
                record,
                Some(projection),
                attributes,
                &parsed,
                candidate,
                ClassTypeScope {
                    class_flags,
                    class_internal,
                    class_superclass,
                    class_interfaces,
                    class_scope,
                },
                budget,
            )?
        } else if let Some(body_proof) = projection.same_class_generic_body_proof.as_ref() {
            (
                generic_method_body_declaration(
                    record,
                    projection,
                    attributes,
                    &parsed,
                    body_proof,
                    class_scope,
                    budget,
                )?,
                "same-run complete AST/Code/SSA formal and return-consumer proof",
            )
        } else {
            (
                generic_method_declaration(
                    record, projection, attributes, &parsed, candidate, false, None,
                )?,
                "same-run AST/SSA parameter-return proof",
            )
        };
        Ok(MethodProjection::Declaration(declaration, raw, proof))
    })();
    match result {
        Ok(MethodProjection::Deferred) => Ok(SignatureProjection::DeferredSameClass),
        Ok(MethodProjection::Declaration(declaration, signature, proof)) => {
            let proof = if same_class == SameClassBinding::Proven {
                format!("{proof}; same-class call binding proved")
            } else {
                proof.to_owned()
            };
            projection
                .project_generic(record, declaration, &signature, &proof, budget)
                .map(|()| SignatureProjection::Settled)
        }
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
        Err(error) => {
            // The old ordinary projection always re-decided the special-erasure refusal here:
            // any other failure keeps the parsed source tail without that refusal, and only the
            // VM-injected name/ordinal mismatch marks it.
            *constructor_signature = if matches!(
                &error,
                Error::InvalidInput { code, .. } if code == "jvm_signature_erasure_mismatch"
            ) {
                constructor_signature.refuse_special_erasure()
            } else {
                EnumConstructorSignature::recognized(constructor_signature.source_tail())
            };
            projection
                .refuse_generic(record, &error.to_string(), budget)
                .map(|()| SignatureProjection::Settled)
        }
    }
}

/// Class bytes, constant pool, and class-variable erasure scope for reading a method Signature.
#[derive(Clone, Copy)]
pub struct SignatureClassPool<'a> {
    pub bytes: &'a [u8],
    pub pool: &'a [CpEntryFacts],
    pub class_scope: &'a [TypeParameterErasure],
}

pub fn staged_same_class_generic_method_contract_with_state(
    record: &ClassSourceMethod,
    state: &GenericCallProjectionState,
    member: &MemberHeader,
    attributes: &MemberAttributes,
    class: SignatureClassPool<'_>,
    budget: &mut Budget,
) -> Result<Option<SameClassGenericMethodContract>> {
    staged_same_class_generic_method_contract_facts(
        record,
        state.generic_signature.is_projected(),
        state.declaration.is_some(),
        member,
        attributes,
        class,
        budget,
    )
}

fn staged_same_class_generic_method_contract_facts(
    record: &ClassSourceMethod,
    generic_signature_projected: bool,
    declaration_present: bool,
    member: &MemberHeader,
    attributes: &MemberAttributes,
    class: SignatureClassPool<'_>,
    budget: &mut Budget,
) -> Result<Option<SameClassGenericMethodContract>> {
    let SignatureClassPool {
        bytes,
        pool,
        class_scope,
    } = class;
    budget.poll()?;
    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
    if !generic_signature_projected
        || record.item.identity.name.0 != member.name.raw().0
        || record.item.identity.descriptor.0 != member.descriptor.raw().0
        || !declaration_present
        || !matches!(
            &record.outcome,
            ClassSourceOutcome::Recovered { .. } | ClassSourceOutcome::NoBody
        )
    {
        return Ok(None);
    }
    same_class_generic_method_contract_from_signature(
        record.item.identity.clone(),
        member,
        attributes,
        bytes,
        pool,
        class_scope,
        budget,
    )
}

pub fn same_class_generic_method_contract_from_signature(
    method: PhysicalMethodId,
    member: &MemberHeader,
    attributes: &MemberAttributes,
    bytes: &[u8],
    pool: &[CpEntryFacts],
    class_scope: &[TypeParameterErasure],
    budget: &mut Budget,
) -> Result<Option<SameClassGenericMethodContract>> {
    let shells = attribute_shells(member, b"Signature");
    if shells.len() != 1 {
        return Ok(None);
    }
    let facts = attribute_facts(bytes, &shells, pool, budget)?;
    let Some(raw) = facts.signature.map(|signature| signature.0) else {
        return Ok(None);
    };
    let parsed = parse_method_signature(&raw, budget)?;
    prove_method_signature_erasure_with_class_scope(
        &parsed,
        &member.descriptor.raw().0,
        &attributes.throws_raw,
        class_scope,
        budget,
    )?;
    Ok(Some(SameClassGenericMethodContract {
        method,
        method_parameters: parsed.type_parameters,
        parameters: parsed.parameters,
        result: parsed.result,
    }))
}

/// Member-family projection inputs for [`project_member_family_generic_signature`].
#[derive(Clone, Copy)]
pub struct MemberFamilySignatureInput<'a> {
    pub disposition: GenericSignatureDisposition,
    pub generic_returns: &'a crate::class_unit::GenericReturnCandidates,
    pub body_proof: Option<&'a SameClassGenericMethodBodyProof>,
    pub member: &'a MemberHeader,
    pub attributes: &'a MemberAttributes,
    pub target: &'a crate::report::MemberInnerTargetInput,
    pub root_return: bool,
    pub source_target: crate::SourceTarget,
}

/// Project the two method Signatures that close the first generic enclosing-member family slice.
/// The caller has already proved the physical root/child relation, capture and complete call
/// closure. This function supplies the root's published Signature scope to the existing method
/// erasure and source-type spelling machinery; it does not infer a type from emitted text.
pub fn project_member_family_generic_signature(
    record: &mut ClassSourceMethod,
    input: MemberFamilySignatureInput<'_>,
    owner: ClassSignatureOwnerContext<'_>,
    budget: &mut Budget,
) -> Result<()> {
    let MemberFamilySignatureInput {
        disposition,
        generic_returns,
        body_proof,
        member,
        attributes,
        target,
        root_return,
        source_target,
    } = input;
    let ClassSignatureOwnerContext {
        bytes,
        pool,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
    } = owner;
    let shells = attribute_shells(member, b"Signature");
    crate::class_unit::channels::generic_decl::prove_member_family_signature_source_slice(
        shells.len(),
        class_scope,
        record.markers.len(),
        disposition.is_refused(),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
    )?;
    let raw = attribute_facts(bytes, &shells, pool, budget)?
        .signature
        .ok_or_else(|| {
            Error::invalid_input(
                "jvm_signature_missing",
                "Signature attribute did not resolve",
            )
        })?
        .0;
    let parsed = parse_method_signature(&raw, budget)?;
    refuse_undeclarable_type_parameter(source_target, &parsed.type_parameters)?;
    crate::class_unit::channels::generic_decl::prove_member_family_method_scope(&parsed)?;
    prove_method_signature_erasure_with_class_scope(
        &parsed,
        &member.descriptor.raw().0,
        &attributes.throws_raw,
        class_scope,
        budget,
    )?;

    // The owning class's collections hold this member's own same-run candidate and committed body
    // proof; a row of another physical class reads none, so no family proof can borrow evidence
    // from the other side.
    let candidate = generic_returns.of(&record.item.identity, record.item.index);
    let proof = body_proof;
    let (declaration, classification) =
        crate::class_unit::channels::generic_decl::member_family_generic_declaration(
            &member.name.raw().0,
            &member.descriptor.raw().0,
            record.item.access_flags,
            record.declaration.is_some(),
            matches!(record.outcome, ClassSourceOutcome::Recovered { .. }),
            matches!(record.outcome, ClassSourceOutcome::NoBody),
            record.no_body_kind.is_some(),
            matches!(
                record.item.body,
                jarde_reader::model::MemberBodyEvidence::CodeAttribute { .. }
            ),
            !record.annotations.attributes.is_empty()
                || !record.parameter_annotations.attributes.is_empty(),
            !record.annotations.refusals.is_empty()
                || !record.parameter_annotations.refusals.is_empty()
                || !record.type_annotations.refusals.is_empty(),
            !record.type_annotations.attributes.is_empty(),
            &record.parameter_annotations.uses_by_position,
            attributes.default.is_some(),
            &attributes.throws,
            !attributes.throws_raw.is_empty(),
            &parsed,
            candidate,
            proof,
            proof.is_none_or(|proof| proof.method == record.item.identity),
            class_flags,
            class_internal,
            class_superclass,
            class_interfaces,
            &class_scope[0],
            target,
            root_return,
            budget,
        )?;
    // `record` is a family-writer clone. Drop only the independently recorded scope refusal;
    // `project_generic` replaces it with the successful family-scope note below.
    record.markers.clear();
    // `record` is a family-writer clone: the projection updates a local draft only, so no
    // caller's row state changes before this `Result` is checked.
    let mut draft = disposition;
    record.project_generic(&mut draft, declaration, &raw, classification, budget)
}

/// Spell one generic constructor only after its same-run body candidate, Signature erasure, and
/// the class-level call-binding gates have all passed. The complete declaration is built before
/// `project_generic` publishes any part of it.
#[allow(clippy::too_many_arguments)]
fn generic_constructor_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    method_scope: &[TypeParameterErasure],
    candidate: Option<&GenericConstructorCandidate>,
    body_proof: Option<&SameClassGenericMethodBodyProof>,
    physical_fields: &[MemberHeader],
    class_internal: &[u8],
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    class_scope: &[TypeParameterErasure],
    class_signature_present: bool,
    budget: &mut Budget,
) -> Result<(String, &'static str)> {
    crate::class_unit::channels::generic_decl::generic_constructor_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        matches!(record.outcome, ClassSourceOutcome::Recovered { .. }),
        projection.markers.is_empty(),
        attributes.default.is_some(),
        !attributes.throws_raw.is_empty(),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
        !record.annotations.refusals.is_empty()
            || !record.parameter_annotations.refusals.is_empty()
            || !record.type_annotations.refusals.is_empty(),
        parsed,
        method_scope,
        candidate,
        body_proof,
        body_proof.is_some_and(|proof| proof.method == record.item.identity),
        physical_fields,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
        class_signature_present,
        budget,
    )
}

/// The initial no-body projection proves the class has no inherited source contract to satisfy.
/// `$` in a binary name is conservatively treated as nested because this projection receives no
/// selected InnerClasses nesting proof.
fn prove_no_body_generic_hierarchy(
    record: &ClassSourceMethod,
    class_internal: &[u8],
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    budget: &mut Budget,
) -> Result<()> {
    crate::class_unit::channels::generic_decl::prove_no_body_generic_hierarchy(
        record.no_body_kind,
        &record.item.name.raw().0,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        budget,
    )
}

/// Re-spell descriptor positions only when the same-run body returned the selected member
/// creation. This is the raw-signature slice: the body's target and qualifier slot constrain every
/// replacement, and the physical descriptor still controls all other positions.
fn project_member_inner_descriptor_path(
    record: &mut ClassSourceMethod,
    candidate: Option<&GenericReturnCandidate>,
    budget: &mut Budget,
) -> Result<()> {
    let Some(candidate) = candidate else {
        return Ok(());
    };
    let (source_type_path, target_owner, qualifier_slot) = match &candidate.value {
        GenericReturnValue::MemberCreation {
            target,
            qualifier_slot,
        } => (
            &target.source_type_path,
            &target.owner,
            Some(*qualifier_slot),
        ),
        GenericReturnValue::StaticMemberCreation { target, .. } => {
            (&target.source_type_path, &target.owner, None)
        }
        _ => return Ok(()),
    };
    let refused = |why| Error::unsupported("member_inner_source_path_unproved", why);
    if record.declaration.is_none()
        || !record.markers.is_empty()
        || !matches!(record.outcome, ClassSourceOutcome::Recovered { .. })
    {
        return Err(refused(
            "the same-run member creation has no complete recovered declaration to project",
        ));
    }
    let signature = method_descriptor(
        &record.item.descriptor.raw().0,
        is_static(record.item.access_flags),
        record.item.access_flags & ACC_VARARGS != 0,
    )
    .ok_or_else(|| refused("physical descriptor cannot be spelled"))?;
    if candidate.parameters.len() != signature.parameters.len() {
        return Err(refused(
            "same-run parameter positions differ from the descriptor",
        ));
    }
    if let Some(qualifier_slot) = qualifier_slot {
        let Some((qualifier_type, _)) = signature
            .parameters
            .iter()
            .find(|(_, slot)| *slot == qualifier_slot)
        else {
            return Err(refused("member qualifier is not a method parameter slot"));
        };
        let Some(outer) = source_type_path.iter().find(|segment| {
            Some(&segment.binary_name)
                == source_type_path
                    .last()
                    .and_then(|segment| segment.enclosing_binary_name.as_ref())
        }) else {
            return Err(refused("selected source path has no enclosing member type"));
        };
        let Some(member) = source_type_path
            .iter()
            .find(|segment| &segment.binary_name == target_owner)
        else {
            return Err(refused("selected source path has no target member type"));
        };
        if qualifier_type != &binary_pool_class_name(&outer.binary_name.0)?
            || member.enclosing_binary_name.as_ref() != Some(&outer.binary_name)
            || member.is_static
            || !outer.is_static
            || source_type_path.last().is_none_or(|last| last != member)
        {
            return Err(refused(
                "selected qualifier, enclosing type, and member path do not agree",
            ));
        }
    }
    if let Some(result) = &signature.returns
        && result != "java.lang.Object"
        && result != &binary_pool_class_name(&target_owner.0)?
    {
        return Err(refused(
            "physical result is neither Object nor the selected member type",
        ));
    }
    for ((_, descriptor_slot), (candidate_slot, name)) in
        signature.parameters.iter().zip(&candidate.parameters)
    {
        if descriptor_slot != candidate_slot || !is_java_identifier(name) {
            return Err(refused("same-run parameter names or slots are incomplete"));
        }
    }

    let mut declaration = record.declaration.clone().expect("checked above");
    let mut mapped_segments = source_type_path.iter().collect::<Vec<_>>();
    mapped_segments.sort_by_key(|segment| std::cmp::Reverse(segment.binary_name.0.len()));
    let mut changed = false;
    for segment in mapped_segments {
        let physical_name = binary_pool_class_name(&segment.binary_name.0)?;
        let expected_count = signature
            .parameters
            .iter()
            .filter(|(ty, _)| descriptor_component_base(ty) == physical_name)
            .count()
            + usize::from(
                signature
                    .returns
                    .as_deref()
                    .is_some_and(|ty| descriptor_component_base(ty) == physical_name),
            );
        if expected_count == 0 {
            continue;
        }
        let source_name = match &candidate.value {
            GenericReturnValue::StaticMemberCreation { target, .. }
                if segment.binary_name == target.owner =>
            {
                target.simple_name.as_str()
            }
            _ => segment.source_name.as_str(),
        };
        let (rewritten, count) = replace_java_type_token(&declaration, &physical_name, source_name);
        // The declaration writer may already have used the same proved source path. Count
        // whole type tokens only: a containing type must not match the prefix of a member type.
        let already_projected = if physical_name != source_name {
            replace_java_type_token(&declaration, source_name, source_name).1
        } else {
            0
        };
        if count + already_projected != expected_count {
            return Err(refused(
                "declaration type positions do not match the physical member descriptor",
            ));
        }
        declaration = rewritten;
        changed = true;
    }
    if !changed {
        return Err(refused(
            "selected member source path does not occur in the physical method declaration",
        ));
    }
    // Keep the projection explicit beside the recovered method so readers can see why the `$`
    // spelling changed. The block itself is reused verbatim from the same run.
    let marker = format!(
        "// jarde: descriptor type path for `{}` follows the same-run proved member creation",
        crate::facts::display_jvm_bytes(target_owner)
    );
    let mut markers = record.markers.clone();
    markers.push(marker);
    let report = match &record.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        _ => unreachable!("checked recovered outcome above"),
    };
    let Some(block) = artifact(&report.text) else {
        return Err(refused("same-run body artifact has no complete block"));
    };
    let text = prefix_method_annotations(
        block_member(&declaration, Placed::Block(block), &markers),
        &record.annotations,
    );
    budget.charge(
        CountedBudgetDimension::OutputBytes,
        u64::try_from(text.len()).unwrap_or(u64::MAX),
    )?;
    record.declaration = Some(declaration);
    record.text = text;
    record.markers = markers;
    Ok(())
}

fn descriptor_component_base(ty: &str) -> &str {
    ty.trim_end_matches("[]")
}

fn replace_java_type_token(text: &str, from: &str, to: &str) -> (String, usize) {
    let is_identifier = |byte: u8| {
        byte.is_ascii_alphanumeric() || byte >= 0x80 || matches!(byte, b'_' | b'$' | b'.')
    };
    let bytes = text.as_bytes();
    let needle = from.as_bytes();
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut count = 0;
    while cursor < bytes.len() {
        let Some(relative) = text[cursor..].find(from) else {
            output.push_str(&text[cursor..]);
            break;
        };
        let start = cursor + relative;
        let end = start + needle.len();
        let left_is_boundary = start == 0 || !is_identifier(bytes[start - 1]);
        let ellipsis_boundary = text[end..].strip_prefix("...").is_some_and(|tail| {
            tail.as_bytes()
                .first()
                .is_none_or(|byte| !is_identifier(*byte))
        });
        let right_is_boundary =
            end == bytes.len() || !is_identifier(bytes[end]) || ellipsis_boundary;
        if left_is_boundary && right_is_boundary {
            output.push_str(&text[cursor..start]);
            output.push_str(to);
            cursor = end;
            count += 1;
        } else {
            let next = start + from.len();
            output.push_str(&text[cursor..next]);
            cursor = next;
        }
    }
    (output, count)
}

#[allow(clippy::too_many_arguments)]
fn body_method_local_generic_throws_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    candidate: Option<&GenericReturnCandidate>,
    class_internal: &[u8],
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    class_scope: &[TypeParameterErasure],
    class_signature_present: bool,
    budget: &mut Budget,
) -> Option<Result<String>> {
    crate::class_unit::channels::generic_decl::body_method_local_generic_throws_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        !projection.markers.is_empty(),
        !record.annotations.refusals.is_empty()
            || !record.parameter_annotations.refusals.is_empty()
            || !record.type_annotations.refusals.is_empty(),
        !record.type_annotations.attributes.is_empty(),
        attributes.default.is_some(),
        parsed,
        candidate,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
        class_signature_present,
        budget,
    )
}

#[allow(clippy::too_many_arguments)]
fn static_method_local_generic_throws_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    candidate: Option<&GenericReturnCandidate>,
    class_internal: &[u8],
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    class_scope: &[TypeParameterErasure],
    class_signature_present: bool,
    budget: &mut Budget,
) -> Option<Result<String>> {
    crate::class_unit::channels::generic_decl::static_method_local_generic_throws_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
        !projection.markers.is_empty(),
        &attributes.throws,
        parsed,
        candidate,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
        class_signature_present,
        budget,
    )
}

fn no_body_generic_method_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    method_scope: &[TypeParameterErasure],
    class_scope: &[TypeParameterErasure],
    budget: &mut Budget,
) -> Result<String> {
    crate::class_unit::channels::generic_decl::no_body_generic_method_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        record.no_body_kind,
        attributes.default.is_some(),
        !record.annotations.refusals.is_empty()
            || !record.parameter_annotations.refusals.is_empty()
            || !record.type_annotations.refusals.is_empty(),
        !record.type_annotations.attributes.is_empty(),
        &record.parameter_annotations.uses_by_position,
        &attributes.throws,
        parsed,
        method_scope,
        class_scope,
        budget,
    )
}

#[derive(Clone, Copy)]
struct ClassTypeScope<'a> {
    class_flags: u16,
    class_internal: &'a [u8],
    class_superclass: Option<&'a [u8]>,
    class_interfaces: &'a [Vec<u8>],
    class_scope: &'a [TypeParameterErasure],
}

/// Spell ordinary parameterized method types only after the reader has proved their erasures.
/// A recovered body's candidate is the same Program/SSA reading that supplied its parameter
/// names; no-body members have no Program and use descriptor slot names.
fn ordinary_parameterized_declaration(
    record: &ClassSourceMethod,
    projection: Option<&GenericCallProjectionState>,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    candidate: Option<&GenericReturnCandidate>,
    class: ClassTypeScope<'_>,
    budget: &mut Budget,
) -> Result<(String, &'static str)> {
    let ClassTypeScope {
        class_flags,
        class_internal,
        class_superclass,
        class_interfaces,
        class_scope,
    } = class;
    // Only this projection's own overlay can carry a tentative body proof: the ordinary per-member
    // path runs before any component commits one, and a committed proof stays in the class's own
    // collection.
    let proof = projection.and_then(|state| state.same_class_generic_body_proof.as_ref());
    crate::class_unit::channels::generic_decl::ordinary_parameterized_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.map_or(record.declaration.is_some(), |state| {
            state.declaration.is_some()
        }),
        matches!(record.outcome, ClassSourceOutcome::Recovered { .. }),
        matches!(record.outcome, ClassSourceOutcome::NoBody),
        record.no_body_kind.is_some(),
        matches!(
            record.item.body,
            jarde_reader::model::MemberBodyEvidence::CodeAttribute { .. }
        ),
        projection.map_or(record.markers.is_empty(), |state| state.markers.is_empty()),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty(),
        !record.annotations.refusals.is_empty()
            || !record.parameter_annotations.refusals.is_empty()
            || !record.type_annotations.refusals.is_empty(),
        !record.type_annotations.attributes.is_empty(),
        &record.parameter_annotations.uses_by_position,
        attributes.default.is_some(),
        &attributes.throws,
        !attributes.throws_raw.is_empty(),
        parsed,
        candidate,
        proof,
        proof.is_none_or(|proof| proof.method == record.item.identity),
        class_flags,
        class_internal,
        class_superclass,
        class_interfaces,
        class_scope,
        budget,
    )
}

#[derive(Clone, Copy)]
struct VoidBodyClassScope<'a> {
    erasures: &'a [TypeParameterErasure],
    class_internal: &'a [u8],
    resolved_inner_classes: &'a [ResolvedInnerClass],
}

fn generic_void_body_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    candidate: Option<&GenericReturnCandidate>,
    scope: VoidBodyClassScope<'_>,
    budget: &mut Budget,
) -> Option<Result<String>> {
    let VoidBodyClassScope {
        erasures,
        class_internal,
        resolved_inner_classes,
    } = scope;
    crate::class_unit::channels::generic_decl::generic_void_body_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
        !projection.markers.is_empty(),
        &attributes.throws,
        !attributes.throws_raw.is_empty(),
        parsed,
        candidate,
        erasures,
        class_internal,
        resolved_inner_classes,
        budget,
    )
}

fn generic_method_body_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    proof: &SameClassGenericMethodBodyProof,
    class_scope: &[TypeParameterErasure],
    budget: &mut Budget,
) -> Result<String> {
    if proof.method != record.item.identity {
        return Err(Error::unsupported(
            "generic_source_shape_unproved",
            "body certificate does not match a preservable generic method declaration",
        ));
    }
    crate::class_unit::channels::generic_decl::generic_method_body_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
        !projection.markers.is_empty(),
        &attributes.throws,
        parsed,
        proof,
        class_scope,
        budget,
    )
}

fn generic_method_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    candidate: Option<&GenericReturnCandidate>,
    method_local_throws_proved: bool,
    first_bound_spelling: Option<&str>,
) -> Result<String> {
    crate::class_unit::channels::generic_decl::generic_method_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
        !projection.markers.is_empty(),
        &attributes.throws,
        parsed,
        candidate,
        method_local_throws_proved,
        first_bound_spelling,
    )
}

#[allow(clippy::too_many_arguments)]
fn generic_null_instance_method_declaration(
    record: &ClassSourceMethod,
    projection: &GenericCallProjectionState,
    attributes: &MemberAttributes,
    parsed: &jarde_reader::signature::MethodSignature,
    candidate: Option<&GenericReturnCandidate>,
    class_internal: &[u8],
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    class_scope: &[TypeParameterErasure],
    class_signature_present: bool,
    budget: &mut Budget,
) -> Option<Result<String>> {
    crate::class_unit::channels::generic_decl::generic_null_instance_method_declaration(
        &record.item.name.raw().0,
        &record.item.descriptor.raw().0,
        record.item.access_flags,
        projection.declaration.is_some(),
        !record.annotations.attributes.is_empty()
            || !record.parameter_annotations.attributes.is_empty()
            || !record.type_annotations.attributes.is_empty(),
        !projection.markers.is_empty(),
        &attributes.throws,
        !attributes.throws_raw.is_empty(),
        parsed,
        candidate,
        class_internal,
        class_flags,
        class_superclass,
        class_interfaces,
        class_scope,
        class_signature_present,
        budget,
    )
}

/// The initializer one field's own `ConstantValue` attribute states (JVMS 4.7.2), as the field's
/// declaration writes it, or `None` when the field's declaration states none.
///
/// The read is [`attribute_facts`] over this field's own `ConstantValue` shell(s) — the reader's one
/// parser for that attribute, and only those shells are handed over, so the `attribute_bytes` charge
/// is exactly this attribute's — and nothing here reads a `<clinit>`, a use site or another member:
/// the initializer is the constant the field's own attribute declares.
///
/// `None` means the attribute is absent. An unsupported literal or damaged attribute returns
/// its error; the caller retains this physical field with a local refusal marker. Budget and
/// cancellation still stop the shared request before any further member work.
pub fn declared_constant_value(
    bytes: &[u8],
    field: &MemberHeader,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<Option<MemberDefault>> {
    if !declares_constant_value(field) {
        return Ok(None);
    }
    let shells = attribute_shells(field, b"ConstantValue");
    let index = attribute_facts(bytes, &shells, pool, budget)?
        .constant_value
        .ok_or_else(|| {
            Error::invalid_input(
                "classfile_invalid_attribute_content",
                "declared ConstantValue has no decoded index",
            )
        })?;
    resolve_constant_value(&field.descriptor.raw().0, index.0, pool).map(Some)
}

/// Spells one method's declaration, and the marker its own spelling needs.
///
/// `class` is the class's own spelling ([`ClassSourceDeclaration::name`]), which a constructor's
/// declaration is written with: the class file names it `<init>`, and Java spells the same
/// declaration with the class's name, so nothing here claims a name the bytes do not state — the raw
/// name stays in [`ClassSourceMethod::item`]. `<clinit>` is spelled as Java's static initializer
/// block (`static`), which is the declaration the class file means.
///
/// `class_flags` are the flags of the class that **declares** this member, which one rule of the
/// spelling needs and the member's own flags cannot state: a member of an interface
/// (`ACC_INTERFACE`, 0x0200) that is neither `static` (0x0008) nor `abstract` (0x0400) and whose
/// declaration carries a `Code` attribute is a `default` member, and `default` is written between
/// its access modifiers and its return type. A class's own member never gains one, and an
/// interface's `static` member stays `static` whichever class flags it sits in.
///
/// The member's own `ACC_VARARGS` (0x0080) is the one fact of the parameter list beside the
/// descriptor ([`method_descriptor`]): when it is set and the descriptor's last parameter is an
/// array, that parameter is written `T...` in place of `T[]`, and every position before it — and
/// the last one of every member without the flag — is written exactly as the descriptor states it.
/// The declaration is all the flag changes: no argument is expanded or boxed here, and the body
/// still reads the slot as the array it is.
///
/// `throws` is the member's own `Exceptions` attribute (JVMS 4.7.4), as the read that resolved it
/// published it: a member that declares one is written `throws A, B` after its parameter list, in
/// the attribute's own order, and a member that declares none — or one whose attribute declares no
/// exception — writes no clause. No exception is inferred from an `athrow`.
///
/// `default` is the already resolved Java value of this member's `AnnotationDefault`
/// (JVMS 4.7.22), written after its parameter list. The caller resolves every present raw
/// value before reaching this spelling path and publishes a refusal if it is unsupported;
/// an absent value alone means no `default` clause. Which class declares the member is not
/// read here: its attribute supplies the value for an annotation, interface or class member.
#[allow(clippy::too_many_arguments)]
pub fn spell_method(
    item: &MethodItem,
    facts: Option<&RecoveryFacts>,
    recovered_parameter_names: Option<&[Option<String>]>,
    class: &str,
    source_names: SourceClassNames<'_>,
    class_flags: u16,
    attributes: Option<&MemberAttributes>,
    default: Option<&MemberDefault>,
    annotations: &MemberAnnotationFacts,
    pool: &[CpEntryFacts],
) -> Spelled {
    let signature = method_descriptor(
        &item.descriptor.raw().0,
        is_static(item.access_flags),
        item.access_flags & ACC_VARARGS != 0,
    );
    let source_names_valid = signature.as_ref().is_some_and(|signature| {
        crate::declaration::method_signature_source_paths_valid(signature, source_names)
    });
    let parameter_count = signature
        .as_ref()
        .map(|signature| signature.parameters.len());
    let mut member_annotations =
        spell_member_annotation_uses(annotations.declaration.clone(), pool, source_names);
    let mut parameter_annotations = spell_parameter_annotation_uses(
        annotations.parameters.clone(),
        pool,
        parameter_count,
        source_names,
    );
    let type_annotations = spell_type_annotation_uses(
        annotations.type_uses.clone(),
        TypeAnnotationContext {
            owner: TypeUseOwner::Method,
            descriptor: &item.descriptor.raw().0,
            declarations: &member_annotations,
            parameter_declarations: Some(&annotations.parameters),
            parameter_count,
        },
        pool,
        source_names,
    );
    let (declaration, marker) = crate::declaration::spell_method_declaration(
        &item.name,
        &item.descriptor,
        item.access_flags,
        matches!(
            item.body,
            jarde_reader::model::MemberBodyEvidence::CodeAttribute { .. }
        ),
        facts,
        recovered_parameter_names,
        class,
        source_names,
        class_flags,
        attributes.map_or(&[][..], |attributes| attributes.throws.as_slice()),
        default,
        &mut member_annotations,
        &mut parameter_annotations,
        &type_annotations.return_uses,
        &type_annotations.parameter_uses,
        attributes.and_then(|attributes| attributes.parameters.as_deref()),
        signature.is_some(),
        source_names_valid,
    );
    let mut spelled = Spelled {
        declaration,
        marker,
        annotations: MemberAnnotationUses::default(),
        parameter_annotations: ParameterAnnotationUses::default(),
        type_annotations: TypeAnnotationUses::default(),
    };
    spelled.annotations = member_annotations;
    spelled.parameter_annotations = parameter_annotations;
    spelled.type_annotations = type_annotations;
    spelled
}

fn field_declaration_with_type(
    item: &FieldItem,
    ty: &str,
    constant: Option<&MemberDefault>,
) -> String {
    crate::declaration::field_declaration_with_type(&item.name, item.access_flags, ty, constant)
}

/// Class-level facts for projecting a field's generic `Signature`.
#[derive(Clone, Copy)]
pub struct FieldSignatureClassContext<'a> {
    pub bytes: &'a [u8],
    pub pool: &'a [CpEntryFacts],
    pub class_internal: &'a [u8],
    pub class_flags: u16,
    pub class_scope: &'a [TypeParameterErasure],
    pub class_header_projected: bool,
    pub java_release: u16,
}

/// Same-class binding and use-site evidence for projecting a field's generic `Signature`.
#[derive(Clone, Copy)]
pub struct FieldSignatureSameClassContext<'a> {
    pub same_class: SameClassBinding,
    pub same_class_note: &'a str,
    pub same_class_field_uses: &'a [SameClassFieldUse],
    pub published_method_parameters: &'a [SameClassPublishedMethodParameters],
}

/// Atomically project one field's generic type after reader erasure proof and the first source
/// compatibility gate. Every refusal keeps the physical descriptor declaration intact.
pub fn project_field_signature(
    record: &mut ClassSourceField,
    member: &MemberHeader,
    constant: Option<&MemberDefault>,
    class: FieldSignatureClassContext<'_>,
    same_class_ctx: FieldSignatureSameClassContext<'_>,
    budget: &mut Budget,
) -> Result<SignatureProjection> {
    let FieldSignatureClassContext {
        bytes,
        pool,
        class_internal,
        class_flags,
        class_scope,
        class_header_projected,
        java_release,
    } = class;
    let FieldSignatureSameClassContext {
        same_class,
        same_class_note,
        same_class_field_uses,
        published_method_parameters,
    } = same_class_ctx;
    let shells = attribute_shells(member, b"Signature");
    if shells.is_empty() {
        return Ok(SignatureProjection::Settled);
    }
    enum FieldProjection {
        Deferred,
        Declaration(String, Vec<u8>),
    }
    let result = (|| -> Result<FieldProjection> {
        let facts = attribute_facts(bytes, &shells, pool, budget)?;
        let raw = facts
            .signature
            .ok_or_else(|| {
                Error::invalid_input("jvm_signature_missing", "Signature did not resolve")
            })?
            .0;
        let parsed = parse_field_signature(&raw, budget)?;
        prove_field_signature_erasure_with_class_scope(
            &parsed,
            &member.descriptor.raw().0,
            class_scope,
            budget,
        )?;

        if same_class == SameClassBinding::Proven {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(same_class_field_uses.len()).unwrap_or(u64::MAX),
            )?;
            for use_site in same_class_field_uses {
                budget.poll()?;
                if use_site.owner != class_internal
                    || use_site.name != member.name.raw().0
                    || use_site.descriptor != member.descriptor.raw().0
                    || !matches!(use_site.opcode, 0xb3 | 0xb5)
                {
                    continue;
                }
                let Some(source) = use_site.write_source.as_ref() else {
                    return Err(Error::unsupported(
                        "field_generic_write_source_unproved",
                        format!(
                            "writer {}@{} has no closed SSA source",
                            use_site.caller, use_site.bci
                        ),
                    ));
                };
                let raw_receiver = raw_field_receiver_source(
                    use_site,
                    class_internal,
                    class_header_projected && !class_scope.is_empty(),
                    published_method_parameters,
                    budget,
                )?;
                let source_complete = raw_receiver
                    || matches!(source, SameClassFieldWriteSource::RawAllocation { .. });
                let assignable = if raw_receiver {
                    raw_field_write_source_assignable(
                        source,
                        &use_site.descriptor,
                        published_method_parameters,
                        java_release,
                        budget,
                    )?
                } else {
                    prove_field_write_source_assignable(
                        source,
                        &parsed.ty,
                        class_scope,
                        published_method_parameters,
                        java_release,
                        budget,
                    )?
                };
                if !assignable || (source_complete && !use_site.source_complete) {
                    return Err(Error::unsupported(
                        "field_generic_write_source_unproved",
                        format!(
                            "writer {}@{} is not source-assignable to the projected field type",
                            use_site.caller, use_site.bci
                        ),
                    ));
                }
            }
        }

        crate::class_unit::channels::generic_decl::prove_field_signature_source(
            record.declaration.is_some(),
            record.markers.is_empty(),
            &record.item.name.raw().0,
            record.item.access_flags,
            class_internal,
            class_header_projected,
            class_flags,
            !record.type_annotations.attributes.is_empty(),
            !record.type_annotations.refusals.is_empty(),
        )?;

        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(pool.len()).unwrap_or(u64::MAX),
        )?;
        if pool.iter().any(|entry| {
            matches!(&entry.kind,
                CpEntryKind::FieldRef { owner, name, descriptor, .. }
                    if owner.0.as_slice() == class_internal
                        && name.0.as_slice() == member.name.raw().0.as_slice()
                        && descriptor.0.as_slice() == member.descriptor.raw().0.as_slice()
            )
        }) {
            // As with methods, the entry is a candidate fact: the class-level inventory of this
            // class's own decoded bodies decides whether a real read/write site keeps accepting the
            // parameterized type. Unproved sites keep the existing refusal.
            match same_class {
                SameClassBinding::Pending => {
                    return Ok(FieldProjection::Deferred);
                }
                SameClassBinding::Proven => {}
                SameClassBinding::OverloadPending => {
                    return Err(Error::unsupported(
                        "field_generic_binding_unproved",
                        "overload-pending binding applies only to methods",
                    ));
                }
                SameClassBinding::Unproved => {
                    return Err(Error::unsupported(
                        "field_generic_body_unproved",
                        format!(
                            "a same-class Fieldref names this field and descriptor; {same_class_note}"
                        ),
                    ));
                }
            }
        }

        let ty = spell_ordinary_signature_type(&parsed.ty, class_scope, budget, 0)?;
        Ok(FieldProjection::Declaration(
            field_declaration_with_type(&record.item, &ty, constant),
            raw,
        ))
    })();
    match result {
        Ok(FieldProjection::Deferred) => Ok(SignatureProjection::DeferredSameClass),
        Ok(FieldProjection::Declaration(declaration, signature)) => {
            let marker = format!(
                "// jarde: field Signature `{}` projected after descriptor erasure and {}",
                comment_text(&String::from_utf8_lossy(&signature)),
                if same_class == SameClassBinding::Proven {
                    comment_text(same_class_note)
                } else {
                    "no same-class Fieldref".to_owned()
                },
            );
            let mut markers = record.markers.clone();
            markers.push(marker);
            let text = declaration_member(&declaration, &markers);
            budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(text.len()).unwrap_or(u64::MAX),
            )?;
            record.declaration = Some(declaration);
            record.markers = markers;
            record.generic_signature_projected = true;
            Ok(SignatureProjection::Settled)
        }
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
        Err(error) => {
            let marker = format!(
                "// jarde: field Signature projection refused for `{}{}`: {}",
                comment_name(&record.item.name),
                comment_name(&record.item.descriptor),
                comment_text(&error.to_string()),
            );
            let mut markers = record.markers.clone();
            markers.push(marker);
            let text =
                declaration_member(record.declaration.as_deref().unwrap_or_default(), &markers);
            budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(text.len()).unwrap_or(u64::MAX),
            )?;
            record.markers = markers;
            Ok(SignatureProjection::Settled)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The text: one class, its members, and the blocks the recovery layer wrote
// ---------------------------------------------------------------------------------------------

// Shared Java writer; the physical records and final publication remain here.
use crate::class_unit::channels::source_proof::{
    Artifact, Placed, artifact, block_member, block_member_text_bytes, comment_name,
    declaration_member, declaration_member_text_bytes, indent, placed_artifact_span,
};

/// One field's written form with a projection's own declaration: the same markers the physical
/// member carries, beside the re-spelled declaration a static member fold states.
pub fn field_member_text(field: &ClassSourceField, declaration: &str) -> String {
    declaration_member(declaration, &field.markers)
}

/// One member written as its markers alone: nothing else about it can be spelled.
fn comment_member(markers: &[String]) -> String {
    crate::class_unit::channels::source_proof::comment_member(markers)
}

/// The markers one recovered member carries, in the order the text writes them.
///
/// The order is the member's own spelling first, then its body's: a name Java cannot spell is a fact
/// about the declaration, and a body that was not recovered is a fact about the block below it.
fn recovered_markers(
    item: &MethodItem,
    spelled: &Spelled,
    report: &RecoveryReport,
    analysis: &ClassSourceRunFacts,
) -> Vec<String> {
    let mut markers = markers_of(spelled);
    markers.extend(run_markers(item, report, analysis));
    markers
}

/// The markers one run's own verdict adds over a spelling: the run's content verdict, and what
/// stopped either of its planes. [`recovered_markers`] writes them after the spelling's own
/// markers; [`ClassSourceMethod::with_rerun_body`] writes them over a body a rerun replaced.
fn run_markers(
    item: &MethodItem,
    report: &RecoveryReport,
    analysis: &ClassSourceRunFacts,
) -> Vec<String> {
    let member = label(item);
    // A run **stopped** before it had an artifact: the artifact is absent, and the marker says which
    // plane of the run ended it. The recovery's *outcome* is what decides this, not the execution
    // plane alone: a run whose evidence phase stopped after the artifact was committed is a produced
    // member with a non-`Complete` execution, and it is marked as such below
    // (`add-demand-driven-core-results`, D1).
    if report.stop().is_some() {
        let stop = stop_code(&report.execution).unwrap_or_else(|| "unstated".to_owned());
        // Two planes can state a stop of the same run, and they can name different causes: the
        // analysis stops first (a refused charge, a damaged body) and the recovery layer then stops
        // on the table that run never published. Both are written, because "the artifact was not
        // produced" and "what stopped the run that would have produced it" are different answers.
        let blamed = match stop_code(&analysis.execution) {
            Some(analysis) => {
                format!("; the analysis of that member did not complete ({analysis})")
            }
            None => String::new(),
        };
        return vec![format!(
            "// jarde: not recovered: the recovery run for `{member}` stopped ({stop}){blamed}"
        )];
    }
    let mut markers = Vec::new();
    match report.content {
        RecoveryContent::ContainsStatements => {}
        RecoveryContent::ExplanationOnly => {
            markers.push(format!(
                "// jarde: not recovered: the recovery run for `{member}` produced no statement (explanation only); the artifact's own comment lines are below"
            ));
            return markers;
        }
        RecoveryContent::NotProduced => {
            markers.push(format!(
                "// jarde: not recovered: the recovery run for `{member}` states that it produced no artifact content; the lines below are what it wrote"
            ));
            return markers;
        }
    }
    if let Some(code) = stop_code(&analysis.execution) {
        markers.push(format!(
            "// jarde: diagnosed stop: the run for `{member}` did not complete ({code}); the text below is what that run produced"
        ));
    }
    if let Some(stop) = stop_code(&report.execution) {
        // The artifact is here and the run is not `Complete`: what stopped is the optional evidence
        // this request selected, and saying so is different from saying the member was not recovered.
        markers.push(format!(
            "// jarde: evidence stopped: the run for `{member}` produced the text below; the evidence it selected stopped ({stop})"
        ));
    }
    markers
}

// ---------------------------------------------------------------------------------------------
// The members, as this presentation builds them
// ---------------------------------------------------------------------------------------------

/// Borrowed class-level facts for projecting a class declaration's generic `Signature`.
#[derive(Clone, Copy)]
pub struct ClassGenericSignatureInput<'a> {
    pub source_target: crate::SourceTarget,
    pub bytes: &'a [u8],
    pub shells: &'a [AttributeShell],
    pub pool: &'a [CpEntryFacts],
    pub nesting: &'a ClassSourceAssemblyContext,
}

impl ClassSourceDeclaration {
    /// The declaration of one class-level item, as this presentation spells it: the simple name
    /// `this_class` states, and the declaration line the kind and the flags state.
    pub fn of(item: ClassDeclarationItem) -> Result<Self> {
        let (name, declaration) = crate::declaration::class_source_declaration(
            &item.declaration.this_class,
            item.declaration.access_flags,
            item.declaration.super_class.as_ref(),
            &item.declaration.interfaces,
        )?;
        Ok(Self {
            item,
            name,
            declaration,
            annotation_attributes: Vec::new(),
            annotation_uses: Vec::new(),
            annotation_refusals: Vec::new(),
            generic_signature: None,
            generic_refusal: None,
        })
    }

    /// Project the class's own Signature only after its parent identities and variable erasures
    /// agree with the physical header — and, for a `$`-nested name, after its own
    /// `InnerClasses` self row proves the member position (the fold's row criteria). The
    /// returned header is the one this publication's scope and type-parameter text, handed to
    /// member signatures and to the fold only when the complete class header was published.
    /// The paired names are the `implements` entries whose published header carries that
    /// interface's own type arguments. Absence and every stop return no pair.
    pub fn project_generic_signature(
        &mut self,
        input: ClassGenericSignatureInput<'_>,
        budget: &mut Budget,
        mut prove_header_parent: impl FnMut(
            ClassHeaderParentPosition,
            &[u8],
            usize,
            &mut Budget,
        ) -> Result<ClassHeaderParentProof>,
    ) -> Result<Option<(ClassGenericHeader, Vec<Vec<u8>>)>> {
        let ClassGenericSignatureInput {
            source_target,
            bytes,
            shells,
            pool,
            nesting,
        } = input;
        let signatures: Vec<_> = shells
            .iter()
            .filter(|shell| shell.name.raw().0 == b"Signature")
            .cloned()
            .collect();
        if signatures.is_empty() {
            return Ok(None);
        }
        type ProjectedClassHeader = (String, ClassGenericHeader, Vec<Vec<u8>>);
        let result = (|| -> Result<Option<ProjectedClassHeader>> {
            let raw = attribute_facts(bytes, &signatures, pool, budget)?
                .signature
                .ok_or_else(|| {
                    Error::invalid_input(
                        "jvm_signature_missing",
                        "class Signature attribute did not resolve",
                    )
                })?;
            let parsed = parse_class_signature(&raw.0, budget)?;
            let Some(shape) =
                crate::class_unit::channels::generic_decl::class_signature_source_shape(&parsed)
            else {
                return Ok(None);
            };
            self.generic_signature = Some(raw.clone());
            let facts = &self.item.declaration;
            let (_, _, interface_only) = shape;
            // The header's own type parameters are Java type identifiers: one the target
            // cannot declare refuses the whole generic header (and with it the class variable
            // scope the members borrow) while the physical header and the raw Signature stay.
            if let Some((name, reason)) = parsed.type_parameters.iter().find_map(|parameter| {
                crate::declaration::undeclarable_type_identifier(source_target, &parameter.name)
            }) {
                return crate::class_unit::channels::generic_decl::class_signature_own_header_refusal(
                    interface_only,
                    &format!(
                        "type parameter `{name}` of the class Signature is {reason}, so Java source target {} cannot declare it",
                        source_target.java_release()
                    ),
                );
            }
            if !crate::class_unit::channels::generic_decl::class_signature_source_header_is_eligible(
                &self.name,
                facts.access_flags,
                shells,
                interface_only,
            )? {
                return Ok(None);
            }
            // A `$` in the class's own name states a nesting claim the header cannot spell on
            // its own: only the class's own InnerClasses self row proves the member position
            // (the same row criteria the member fold requires of a child). The refusal keeps
            // the chain head's exact code and message, so a row that does not join, a local or
            // anonymous shape, or a synthetic `$`-spelled top-level class stays blocked.
            if self.name.contains('$')
                && !crate::class_unit::channels::nested_family::prove_nested_member_position(
                    &facts.this_class.raw().0,
                    facts.access_flags,
                    nesting,
                    budget,
                )?
            {
                return crate::class_unit::channels::generic_decl::class_signature_own_header_refusal(
                    interface_only,
                    "class kind, nesting, name, or type-use annotations lack a faithful generic header position",
                );
            }
            let physical_super = match facts.super_class.as_ref() {
                Some(physical_super) => physical_super,
                None => {
                    return crate::class_unit::channels::generic_decl::class_signature_own_header_refusal(
                        interface_only,
                        "physical superclass is absent",
                    );
                }
            };
            if facts.access_flags & ACC_INTERFACE != 0
                && physical_super.raw().0 != b"java/lang/Object"
            {
                return crate::class_unit::channels::generic_decl::class_signature_own_header_refusal(
                    interface_only,
                    "interface physical superclass is not java/lang/Object",
                );
            }
            let physical_interfaces: Vec<Vec<u8>> = facts
                .interfaces
                .iter()
                .map(|name| name.raw().0.clone())
                .collect();
            let proof = prove_class_signature_erasure(
                &parsed,
                &physical_super.raw().0,
                &physical_interfaces,
                budget,
            )?;
            let Some((declaration, type_parameters, header_interface_arguments)) =
                crate::class_unit::channels::generic_decl::project_class_signature_source_header(
                    parsed,
                    &proof,
                    shape,
                    &self.name,
                    &facts.this_class,
                    facts.access_flags,
                    physical_super,
                    &facts.interfaces,
                    &physical_interfaces,
                    budget,
                    &mut prove_header_parent,
                )?
            else {
                return Ok(None);
            };
            budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(declaration.len()).unwrap_or(u64::MAX),
            )?;
            // Built only past the last fallible step of the closure, so a stop never leaves a
            // carried header beside a refusal.
            Ok(Some((
                declaration,
                ClassGenericHeader {
                    scope: proof,
                    type_parameters,
                },
                header_interface_arguments,
            )))
        })();
        match result {
            Ok(Some((declaration, header, header_interface_arguments))) => {
                self.declaration = declaration;
                Ok(Some((header, header_interface_arguments)))
            }
            Ok(None) => {
                // Nothing was published, so no entry may claim a header that carries type
                // arguments: the assignment above only carries the raw attribute for the paths
                // below it, and a gate that answered `Ok(None)` (the total gate, or an
                // interface-only class whose own header gates did not pass) leaves the physical
                // declaration exactly as it was.
                self.generic_signature = None;
                Ok(None)
            }
            Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                self.generic_refusal = Some(format!("projection stopped: {error}"));
                Err(error)
            }
            Err(error) => {
                self.generic_refusal = Some(error.to_string());
                Ok(None)
            }
        }
    }

    pub fn with_annotations(
        mut self,
        attributes: Vec<ClassAnnotationAttribute>,
        pool: &[CpEntryFacts],
        source_names: SourceClassNames<'_>,
    ) -> Self {
        crate::class_unit::channels::metadata_unit::spell_class_annotation_uses(
            &attributes,
            pool,
            source_names,
            &mut self.annotation_uses,
            &mut self.annotation_refusals,
        );
        self.annotation_attributes = attributes;
        self
    }
}

/// Supply the selected physical facts to the Java package-info source certificate.
pub fn proved_package_info_source(
    declaration: &ClassSourceDeclaration,
    facts: &ClassMemberFacts,
    class_version: (u16, u16),
    structure_complete: bool,
    execution: &ExecutionReport,
) -> std::result::Result<String, &'static str> {
    crate::class_unit::channels::metadata_unit::proved_package_info_source(
        facts,
        class_version,
        structure_complete,
        execution,
        &declaration.annotation_attributes,
        &declaration.annotation_uses,
        &declaration.annotation_refusals,
    )
}

/// Supply the selected physical facts to the Java 9+ module-info source certificate.
pub fn proved_module_info_source(
    source_target: crate::SourceTarget,
    declaration: &ClassSourceDeclaration,
    facts: &ClassMemberFacts,
    class_version: (u16, u16),
    structure_complete: bool,
    execution: &ExecutionReport,
    module: &jarde_reader::classfile::ModuleFacts,
) -> std::result::Result<String, &'static str> {
    crate::class_unit::channels::metadata_unit::proved_module_info_source(
        source_target,
        facts,
        class_version,
        structure_complete,
        execution,
        module,
        ModuleAnnotationFacts {
            uses: &declaration.annotation_uses,
            refusals: &declaration.annotation_refusals,
        },
    )
}

impl ClassSourceField {
    /// Retain the physical field and its explicit initializer gap after a local metadata refusal.
    pub fn refuse_constant_value(&mut self, error: &Error) {
        self.markers.push(format!(
            "// jarde: ConstantValue refused for field record {} `{}`: {}",
            self.item.index,
            comment_text(&format!(
                "{}:{}",
                String::from_utf8_lossy(&self.item.name.raw().0),
                String::from_utf8_lossy(&self.item.descriptor.raw().0)
            )),
            comment_text(&error.to_string()),
        ));
    }

    /// One field record with the spelling the text writes for it, initializer included when the
    /// field's own `ConstantValue` attribute (JVMS 4.7.2) states one. Nothing is inferred from a
    /// `<clinit>` or a use site, so the one `=` this presentation writes is the one the field's own
    /// attribute states. The root only prepares the physical annotation metadata; the one field
    /// declaration policy writes the proved type uses into the type's own slot.
    pub fn of(
        item: FieldItem,
        source_names: SourceClassNames<'_>,
        constant: Option<&MemberDefault>,
        annotations: MemberAnnotationFacts,
        pool: &[CpEntryFacts],
    ) -> Self {
        let mut member_annotations =
            spell_member_annotation_uses(annotations.declaration, pool, source_names);
        let type_annotations = spell_type_annotation_uses(
            annotations.type_uses,
            TypeAnnotationContext {
                owner: TypeUseOwner::Field,
                descriptor: &item.descriptor.raw().0,
                declarations: &member_annotations,
                parameter_declarations: None,
                parameter_count: None,
            },
            pool,
            source_names,
        );
        let (declaration, marker) = crate::declaration::spell_field_declaration(
            &item.name,
            &item.descriptor,
            item.access_flags,
            source_names,
            constant,
            &type_annotations.field_uses,
            &mut member_annotations,
        );
        let spelled = Spelled {
            declaration,
            marker,
            annotations: member_annotations,
            parameter_annotations: ParameterAnnotationUses::default(),
            type_annotations,
        };
        let markers = markers_of(&spelled);
        Self {
            item,
            declaration: spelled.declaration,
            generic_signature_projected: false,
            annotations: spelled.annotations,
            type_annotations: spelled.type_annotations,
            markers,
        }
    }
}

impl ClassSourceMethod {
    /// Adapt test facts to Java's integer-name placement policy.
    pub fn integer_constant_projection_text(&self, body: &str) -> Option<String> {
        crate::class_unit::channels::source_proof::integer_constant_projection_text(
            self.declaration.as_deref(),
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.annotations,
            body,
        )
    }

    /// This member's text with its body replaced by the assert projection's staged statements,
    /// keeping the original envelope the recovery wrote and every marker already placed.
    ///
    /// The markers are kept rather than refused (unlike the integer-constant projection): the
    /// assert fold replaces statement text inside the same block, and a marker another
    /// projection placed above the declaration states a fact this replacement does not touch.
    /// A member whose current body is not its own AST's emission is refused by the caller before
    /// this composes anything. Tests call the proof directly; the assembly paths stage the
    /// projection through [`crate::bridge`], which composes this text itself.
    pub fn assert_projection_text(&self, body: &str) -> Option<String> {
        crate::class_unit::channels::source_proof::assert_projection_text(
            self.declaration.as_deref(),
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.annotations,
            body,
        )
    }
    /// The one physical-recovery marker that may be replaced by a later complete family re-run.
    /// It remains on this physical record; only the separately assembled source text omits it.
    pub fn has_only_explanation_marker(&self) -> bool {
        crate::class_unit::channels::source_proof::has_only_explanation_marker(
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.item.name,
            &self.item.descriptor,
        )
    }

    /// Stage the entire declaration, body placement and source note before publishing them.
    ///
    /// The caller owns the disposition: a publication sets `disposition` to `Projected`, and a
    /// member this outcome cannot place, or a budget stop, leaves it as it was.
    pub fn project_generic(
        &mut self,
        disposition: &mut GenericSignatureDisposition,
        declaration: String,
        signature: &[u8],
        proof: &str,
        budget: &mut Budget,
    ) -> Result<()> {
        let placed = match &self.outcome {
            ClassSourceOutcome::Recovered { report, .. } => {
                let Some(body) = artifact(&report.text) else {
                    return Ok(());
                };
                Placed::Block(body)
            }
            ClassSourceOutcome::NoBody if self.no_body_kind.is_some() => Placed::Without,
            _ => return Ok(()),
        };
        let marker = format!(
            "// jarde: generic Signature `{}` projected after descriptor erasure and {proof}",
            comment_text(&String::from_utf8_lossy(signature)),
        );
        let mut markers = self.markers.clone();
        markers.push(marker);
        let text = prefix_method_annotations(
            match placed {
                Placed::Without => declaration_member(&declaration, &markers),
                body => block_member(&declaration, body, &markers),
            },
            &self.annotations,
        );
        budget.charge(
            CountedBudgetDimension::OutputBytes,
            u64::try_from(text.len()).unwrap_or(u64::MAX),
        )?;
        self.declaration = Some(declaration);
        self.text = text;
        self.markers = markers;
        *disposition = GenericSignatureDisposition::Projected;
        Ok(())
    }

    /// A typed-only method reference cannot be left under a raw descriptor header if its
    /// class-source Signature transaction failed (including an output-budget stop). Retain the
    /// physical report for inspection, but publish only an explicit incomplete-source marker.
    pub fn withhold_unprojected_functional_body(
        &mut self,
        disposition: GenericSignatureDisposition,
    ) {
        if disposition.is_projected() {
            return;
        }
        let marker = format!(
            "// jarde: typed functional source for `{}` withheld because its generic declaration was not projected",
            label(&self.item),
        );
        self.markers.push(marker);
        self.text = comment_member(&self.markers);
    }

    /// Replaces this member's complete Java declaration with the supplied proof marker while
    /// retaining its physical declaration and original recovery outcome for the report.
    pub fn project_bridge(&mut self, marker: String) {
        self.markers.push(marker);
        self.text = comment_member(&self.markers);
    }

    pub fn array_projection_text(&self, recovery_text: &str, marker: String) -> Option<String> {
        let declaration = self.declaration.as_ref()?;
        let artifact = artifact(recovery_text)?;
        let mut markers = self.markers.clone();
        markers.push(marker);
        Some(prefix_method_annotations(
            block_member(declaration, Placed::Block(artifact), &markers),
            &self.annotations,
        ))
    }

    /// This member's text re-emitted from a projection's own body, with one marker per projected
    /// site inside the block. Same shape as [`Self::array_projection_text`], for the member-level
    /// lambda-site rewrites that carry several markers at once.
    pub fn lambda_projection_text(
        &self,
        recovery_text: &str,
        markers: &[String],
    ) -> Option<String> {
        self.projected_body_method_text(recovery_text, None, markers)
    }

    /// Whether a fresh emission of this member's own same-run AST is still exactly the body this
    /// member shows — the safety check a projection that re-emits the whole body makes before it
    /// replaces anything. The comparison is the block's own region, line by line without
    /// indentation, so a marker written beside the declaration does not fail it, while a body
    /// another projection already rewrote does. Such a member keeps its physical presentation.
    pub fn matches_current_text(&self, recovery_text: &str) -> bool {
        crate::class_unit::channels::source_proof::matches_current_text(
            self.declaration.as_deref(),
            &self.text,
            recovery_text,
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.item.name,
            &self.item.descriptor,
        )
    }

    /// Supply the existing projection facts to the Java-owned declared-cohort replay policy. The
    /// caller supplies this member's exact committed body proof, which is what the class's own
    /// [`crate::class_unit::GenericMethodBodyProofs`] holds for the row.
    pub fn matches_declared_projection_input(
        &self,
        disposition: GenericSignatureDisposition,
        body_proof: Option<&SameClassGenericMethodBodyProof>,
        budget: &mut Budget,
    ) -> Result<bool> {
        crate::class_unit::channels::source_proof::matches_declared_projection_input(
            self.declaration.as_deref(),
            &self.text,
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.annotations,
            &self.item.name,
            &self.item.descriptor,
            disposition.is_projected(),
            body_proof,
            budget,
        )
    }

    /// This member's declaration with the companion's method name replaced by its renamed,
    /// non-conflicting spelling. `None` unless the name occurs exactly once in the declaration —
    /// the rename is surgical or it is not made at all.
    pub fn renamed_declaration(&self, old: &str, new: &str) -> Option<String> {
        let declaration = self.declaration.as_deref()?;
        let from = format!(" {old}(");
        let to = format!(" {new}(");
        if declaration.matches(&from).count() != 1 {
            return None;
        }
        Some(declaration.replacen(&from, &to, 1))
    }

    /// This member's complete text with a renamed declaration and the rename's own marker inside
    /// the body block, stating the physical name the class file still declares. The rename is
    /// composed on `base` — the member's current text, or a staged body projection of it.
    pub fn lambda_rename_text(
        &self,
        renamed_declaration: &str,
        marker: &str,
        base: Option<&str>,
    ) -> Option<String> {
        let declaration = self.declaration.as_deref()?;
        let original_line = format!("    {declaration} {{\n");
        let renamed_line = format!("    {renamed_declaration} {{\n");
        let text = base.unwrap_or(&self.text);
        if text.matches(&original_line).count() != 1 {
            return None;
        }
        let mut text = text.replacen(&original_line, &renamed_line, 1);
        let marker_line = indent(&format!("{marker}\n"), 2);
        text.insert_str(renamed_line.len(), &marker_line);
        Some(text)
    }

    /// Places one projected body inside this member's declaration and markers — the exact
    /// composition [`Self::lambda_projection_text`] performs, with the one extension a member
    /// fold needs: the declaration line may be the fold's own re-spelled spelling. The markers
    /// are this member's own followed by the projection's added lines, in the first pass's own
    /// order, so a projected body placed here lands byte-for-byte where the first pass put it.
    pub fn projected_body_method_text(
        &self,
        body: &str,
        declaration_override: Option<&str>,
        extra_markers: &[String],
    ) -> Option<String> {
        crate::class_unit::channels::source_proof::projected_body_method_text(
            self.declaration.as_deref(),
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.item.name,
            &self.item.descriptor,
            &self.annotations,
            body,
            declaration_override,
            extra_markers,
        )
    }

    /// The span mapping of [`Self::projected_body_method_text`]: one single-line span of the
    /// projected body, translated through the same placement, and verified against the composed
    /// text exactly as the physical member's mapping is.
    pub fn projected_body_span(
        &self,
        body: &str,
        declaration_override: Option<&str>,
        extra_markers: &[String],
        start: usize,
        end: usize,
    ) -> Option<(usize, usize)> {
        crate::class_unit::channels::source_proof::projected_body_span(
            self.declaration.as_deref(),
            match &self.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                _ => None,
            },
            &self.markers,
            &self.item.name,
            &self.item.descriptor,
            &self.annotations,
            body,
            declaration_override,
            extra_markers,
            start,
            end,
        )
    }

    /// Spells one fully recovered method inside a class-source anonymous expression. The method
    /// declaration and annotations come from its own selected physical class; `body` is emitted
    /// from that method's same-run AST at the corresponding nested indentation.
    pub fn anonymous_projection_text(&self, body: &str) -> Option<String> {
        crate::class_unit::channels::source_proof::anonymous_projection_text(
            self.declaration.as_deref(),
            matches!(self.outcome, ClassSourceOutcome::Recovered { .. }),
            &self.markers,
            (
                &self.annotations,
                &self.parameter_annotations,
                &self.type_annotations,
            ),
            self.item.access_flags,
            body,
        )
    }

    pub fn anonymous_projection_text_at(
        &self,
        body: &str,
        declaration_indent: usize,
    ) -> Option<String> {
        crate::class_unit::channels::source_proof::anonymous_projection_text_at(
            self.declaration.as_deref(),
            matches!(self.outcome, ClassSourceOutcome::Recovered { .. }),
            &self.markers,
            (
                &self.annotations,
                &self.parameter_annotations,
                &self.type_annotations,
            ),
            self.item.access_flags,
            body,
            declaration_indent,
        )
    }

    pub fn anonymous_return_projection_text(&self, body: &str) -> Option<String> {
        crate::class_unit::channels::source_proof::anonymous_return_projection_text(
            self.declaration.as_deref(),
            matches!(self.outcome, ClassSourceOutcome::Recovered { .. }),
            &self.markers,
            (
                &self.annotations,
                &self.parameter_annotations,
                &self.type_annotations,
            ),
            body,
        )
    }

    pub(crate) fn anonymous_return_projection(
        &self,
        body: &crate::report::ClassSourceAnonymousReturn,
        anchors: Vec<MemberFamilyPhysicalAnchor>,
    ) -> Option<MemberFamilyMethodText> {
        crate::class_unit::channels::source_proof::anonymous_return_projection(
            self.declaration.as_deref(),
            matches!(self.outcome, ClassSourceOutcome::Recovered { .. }),
            &self.markers,
            (
                &self.annotations,
                &self.parameter_annotations,
                &self.type_annotations,
            ),
            body,
            |text, start, end| MemberFamilyMethodText {
                index: self.item.index,
                text,
                derived: vec![MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::NestedAnonymousExpression,
                    start,
                    end,
                    anchors,
                }],
            },
        )
    }

    /// [`Self::anonymous_return_projection`] for a member whose text must keep the prefix its writer
    /// already emitted. That prefix is the annotation lines, then each marker indented one level
    /// and the declaration line, when the method text begins with that sequence. Otherwise it is
    /// the annotation lines and the declaration line alone — the shape [`block_member`] writes,
    /// whose markers sit inside the braces and are not part of the retained prefix.
    ///
    /// [`crate::class_unit::channels::source_proof::anonymous_return_projection_text`] composes the member text itself and therefore
    /// has to refuse a member that carries a marker (it cannot reproduce one byte for byte: the
    /// generic Signature refusal writes its line one level in, while the recovery-time composer
    /// writes its own two). The statement placement keeps the matching writer prefix instead, and
    /// the envelope the recovery layer wrote inside the block is dropped exactly as the composed
    /// placement drops it. `body` is the **statements** form
    /// [`crate::report::emit_class_source_anonymous_return`] writes, and its expression range
    /// is translated through this placement.
    pub(crate) fn projected_statements_method_text(
        &self,
        body: &crate::report::ClassSourceAnonymousReturn,
        anchors: Vec<MemberFamilyPhysicalAnchor>,
    ) -> Option<MemberFamilyMethodText> {
        crate::class_unit::channels::source_proof::projected_statements_method_text(
            self.declaration.as_deref(),
            matches!(self.outcome, ClassSourceOutcome::Recovered { .. }),
            &self.markers,
            &self.annotations,
            &self.text,
            body,
            |text, start, end| MemberFamilyMethodText {
                index: self.item.index,
                text,
                derived: vec![MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::NestedAnonymousExpression,
                    start,
                    end,
                    anchors,
                }],
            },
        )
    }

    /// One member whose declaration carries no `Code` attribute: the declaration Java spells for it
    /// (`public abstract void run();`) and the markers that say why it has no body here. `kind` is
    /// what the member's own flags declare, which decides the form: an `abstract` or `native` member
    /// is written as the body-less declaration Java writes for it, and one that declares neither is
    /// written as a block whose whole content is the marker.
    pub fn no_body(item: MethodItem, kind: Option<NoBodyKind>, spelled: Spelled) -> Self {
        let mut markers = markers_of(&spelled);
        let member = label(&item);
        markers.push(match kind {
            Some(NoBodyKind::Abstract) => format!(
                "// jarde: no body: the member `{member}` is declared abstract and its declaration \
                 carries no Code attribute"
            ),
            Some(NoBodyKind::Native) => format!(
                "// jarde: no body: the member `{member}` is declared native and its declaration \
                 carries no Code attribute"
            ),
            None => format!(
                "// jarde: no body: the member `{member}` declares no Code attribute and is neither \
                 abstract nor native"
            ),
        });
        let text = match &spelled.declaration {
            Some(declaration) if kind.is_some() => declaration_member(declaration, &markers),
            Some(declaration) => block_member(declaration, Placed::Without, &markers),
            None => comment_member(&markers),
        };
        let text = prefix_method_annotations(text, &spelled.annotations);
        Self {
            item,
            no_body_kind: kind,
            declaration: spelled.declaration,
            annotations: spelled.annotations,
            parameter_annotations: spelled.parameter_annotations,
            type_annotations: spelled.type_annotations,
            text,
            markers,
            outcome: ClassSourceOutcome::NoBody,
        }
    }

    /// One member whose raw descriptor is not one this presentation can read: no declaration, no
    /// run, and the markers that state both.
    pub fn unspelled(item: MethodItem, spelled: Spelled) -> Self {
        let markers = markers_of(&spelled);
        Self {
            item,
            no_body_kind: None,
            declaration: None,
            text: comment_member(&markers),
            annotations: spelled.annotations,
            parameter_annotations: spelled.parameter_annotations,
            type_annotations: spelled.type_annotations,
            markers,
            outcome: ClassSourceOutcome::Unspelled,
        }
    }

    /// One member whose own run was refused before it produced a report.
    pub fn refused(
        item: MethodItem,
        spelled: Spelled,
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    ) -> Self {
        let mut markers = markers_of(&spelled);
        markers.push(format!(
            "// jarde: not recovered: the run for `{}` was refused ({})",
            label(&item),
            stop_code(&execution).unwrap_or_else(|| "reason not stated".to_owned())
        ));
        let text = match &spelled.declaration {
            Some(declaration) => block_member(declaration, Placed::Without, &markers),
            None => comment_member(&markers),
        };
        let text = prefix_method_annotations(text, &spelled.annotations);
        Self {
            item,
            no_body_kind: None,
            declaration: spelled.declaration,
            annotations: spelled.annotations,
            parameter_annotations: spelled.parameter_annotations,
            type_annotations: spelled.type_annotations,
            text,
            markers,
            outcome: ClassSourceOutcome::Refused {
                execution,
                diagnostics,
            },
        }
    }

    /// One member one recovery run presented, with the facts of that same run.
    pub fn recovered(
        item: MethodItem,
        spelled: Spelled,
        report: Box<RecoveryReport>,
        analysis: ClassSourceRunFacts,
    ) -> Self {
        let mut markers = recovered_markers(&item, &spelled, &report, &analysis);
        let placed = if report.text.is_empty() {
            Placed::Without
        } else {
            match artifact(&report.text) {
                Some(artifact) => Placed::Block(artifact),
                None => {
                    markers.push(not_placed_marker(&item));
                    Placed::Quoted(&report.text)
                }
            }
        };
        let text = match &spelled.declaration {
            Some(declaration) => block_member(declaration, placed, &markers),
            None => comment_member(&markers),
        };
        let text = prefix_method_annotations(text, &spelled.annotations);
        Self {
            item,
            no_body_kind: None,
            declaration: spelled.declaration,
            annotations: spelled.annotations,
            parameter_annotations: spelled.parameter_annotations,
            type_annotations: spelled.type_annotations,
            text,
            markers,
            outcome: ClassSourceOutcome::Recovered { report, analysis },
        }
    }

    /// Replaces this record's body with one **rerun's** (change
    /// `recover-nested-class-literal-values`, correction round): the class-source assembly reran
    /// the member under a presentation that keeps member classes pool-spelled, and the run refused
    /// what the first run had recovered. Everything the rerun did not decide stays exactly as the
    /// first presentation wrote it — the declaration, its annotations, and every marker outside
    /// the body (a member-name alias, a refused generic Signature projection) are facts about the
    /// member and the first run's spelling, not about the body — and the run's own verdict writes
    /// the run-level markers after them.
    pub fn with_rerun_body(
        mut self,
        report: Box<RecoveryReport>,
        analysis: ClassSourceRunFacts,
    ) -> Self {
        let placed = if report.text.is_empty() {
            Placed::Without
        } else {
            match artifact(&report.text) {
                Some(artifact) => Placed::Block(artifact),
                None => {
                    self.markers.push(not_placed_marker(&self.item));
                    Placed::Quoted(&report.text)
                }
            }
        };
        let text = match &self.declaration {
            Some(declaration) => block_member(declaration, placed, &self.markers),
            None => comment_member(&self.markers),
        };
        self.text = prefix_method_annotations(text, &self.annotations);
        self.markers
            .extend(run_markers(&self.item, &report, &analysis));
        self.outcome = ClassSourceOutcome::Recovered { report, analysis };
        self
    }
}

/// The markers one spelling carries, as the vector the member record publishes.
fn class_source_body_lines_match(left: &str, right: &str) -> bool {
    left.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .eq(right.lines().map(str::trim).filter(|line| !line.is_empty()))
}

fn markers_of(spelled: &Spelled) -> Vec<String> {
    let mut markers = spelled.marker.clone().into_iter().collect::<Vec<_>>();
    markers.extend(spelled.annotations.refusals.iter().map(|reason| {
        format!(
            "// jarde: member annotation refused: {}",
            comment_text(reason)
        )
    }));
    markers.extend(spelled.parameter_annotations.refusals.iter().map(|reason| {
        format!(
            "// jarde: parameter annotation refused: {}",
            comment_text(reason)
        )
    }));
    markers.extend(spelled.type_annotations.refusals.iter().map(|reason| {
        format!(
            "// jarde: type annotation refused: {}",
            comment_text(reason)
        )
    }));
    markers
}

use crate::class_unit::channels::source_proof::prefix_method_annotations;

/// The already-proved choices and bookkeeping that control one class-text assembly.
pub struct ClassSourceTextContext<'a> {
    pub source_target: crate::SourceTarget,
    pub initializer_field_order: Option<&'a [usize]>,
    pub declared_methods: u64,
    pub member_table: Option<&'a MemberTableStop>,
    pub execution: &'a ExecutionReport,
    pub enum_projection: Option<&'a ClassSourceEnumProjectionTexts>,
    pub array_helper_indices: Option<&'a [u64]>,
    pub member_texts: Option<&'a [ClassSourceProjectedMemberText]>,
    pub array_helper_markers: Option<&'a [String]>,
    /// Physical field indices the assembled text omits: the assert projection's hidden switch
    /// field. `None` when no projection staged one, which is the assembly of every class that
    /// keeps its fields physical.
    pub hidden_fields: Option<&'a [u64]>,
}

impl<'a> ClassSourceTextContext<'a> {
    /// The plain baseline both method-projection readers replay the ordinary root with: every
    /// projection input off, so the render carries exactly the writer's default placements.
    fn for_method_projection(root: &'a ClassSourceReport) -> Option<Self> {
        Some(Self {
            source_target: root.source_target,
            initializer_field_order: None,
            declared_methods: u64::try_from(root.methods.len()).ok()?,
            member_table: None,
            execution: &root.execution,
            enum_projection: None,
            array_helper_indices: None,
            member_texts: None,
            array_helper_markers: None,
            hidden_fields: None,
        })
    }
}

/// The initializer field order a proved initializer group staged, derived from the proof the
/// report already carries: proved fields in their `<clinit>` write order, every other field after
/// them in physical order — the same permutation `jarde::facade`'s first pass staged, read here
/// from the serialized fact instead of being recomputed. `None` exactly when the first pass kept
/// the physical order (no proved group).
pub fn initializer_field_order_from_proof(
    proof: &ClassSourceInitializerProof,
    fields: &[ClassSourceField],
) -> Option<Vec<usize>> {
    let field_indices: Vec<u64> = fields.iter().map(|field| field.item.index).collect();
    crate::class_unit::channels::initializers::initializer_field_order_from_proof(
        proof,
        &field_indices,
    )
}

/// Borrowed class records consumed when spelling an ordinary enum projection.
#[derive(Clone, Copy)]
pub struct EnumProjectionRecords<'a> {
    pub declaration: &'a ClassSourceDeclaration,
    pub fields: &'a [ClassSourceField],
    pub methods: &'a [ClassSourceMethod],
    pub constructor_signatures: &'a EnumConstructorSignatures,
}

pub fn prepare_enum_constant_source_projection(
    records: EnumProjectionRecords<'_>,
    group: &crate::class_unit::channels::enum_unit::ProvedOrdinaryEnumConstantGroup,
    terminal_constructor_body: Option<String>,
    initializer: Option<(u64, String)>,
    budget: &mut Budget,
) -> Result<Option<ClassSourceEnumProjectionTexts>> {
    let EnumProjectionRecords {
        declaration,
        fields,
        methods,
        constructor_signatures,
    } = records;
    crate::class_unit::channels::source_proof::prepare_enum_constant_source_projection(
        &declaration.name,
        fields,
        methods,
        group,
        terminal_constructor_body,
        initializer,
        |field| {
            (
                field.item.index,
                &field.item.identity.owner,
                field.item.name.raw().0.as_slice(),
                field.item.descriptor.raw().0.as_slice(),
                field.item.access_flags,
                field.declaration.is_some(),
                field.markers.as_slice(),
            )
        },
        |method| {
            (
                method.item.index,
                &method.item.identity.owner,
                method.item.name.raw().0.as_slice(),
                method.item.descriptor.raw().0.as_slice(),
                method.item.access_flags,
            )
        },
        |method| {
            let signature = constructor_signatures.of(&method.item.identity, method.item.index);
            (
                method.declaration.is_some(),
                signature.source_tail(),
                signature.erasure_refused(),
                method.markers.as_slice(),
                &method.annotations,
                &method.parameter_annotations,
                &method.type_annotations,
            )
        },
        budget,
    )
}

/// Place the members retained by the proved body group directly inside their owning constant.
/// The method text is the selected child's same-run member artifact, not parsed class source.
pub fn prepare_enum_constant_body_source_projection(
    declaration: &ClassSourceDeclaration,
    fields: &[ClassSourceField],
    methods: &[ClassSourceMethod],
    constructor_signatures: &EnumConstructorSignatures,
    group: &ProvedEnumConstantBodyGroup,
    shape: &crate::class_unit::channels::source_proof::PendingEnumConstantBodyGroupShape,
    budget: &mut Budget,
) -> Result<Option<ClassSourceEnumProjectionTexts>> {
    crate::class_unit::channels::source_proof::prepare_enum_constant_body_source_projection(
        &declaration.item.definition,
        &declaration.name,
        fields,
        methods,
        &group.constants,
        group.constructor_text.as_ref(),
        group.constructor_user_tail.as_ref(),
        shape,
        |field| {
            (
                field.item.index,
                &field.item.identity.owner,
                field.item.name.raw().0.as_slice(),
                field.declaration.is_some(),
                field.markers.is_empty(),
            )
        },
        |method| {
            (
                method.item.index,
                &method.item.identity,
                method.item.access_flags,
                method.item.name.raw().0.as_slice(),
                method.item.descriptor.raw().0.as_slice(),
            )
        },
        |method| {
            (
                method.declaration.is_some(),
                method.markers.is_empty(),
                matches!(method.outcome, ClassSourceOutcome::Recovered { .. }),
                method.text.as_str(),
                constructor_signatures
                    .of(&method.item.identity, method.item.index)
                    .source_tail(),
            )
        },
        |constant| {
            (
                constant.field_index,
                constant.constructor_bci,
                constant.source_arguments.as_slice(),
                constant.subclass.as_ref(),
                constant.methods.as_deref(),
            )
        },
        budget,
    )
}

/// The marker of a produced artifact whose shape this presentation does not recognize.
fn not_placed_marker(item: &MethodItem) -> String {
    format!(
        "// jarde: not placed: the recovery artifact for `{}` is not a block this presentation can \
         place, so its text is quoted below line by line",
        label(item)
    )
}

/// The class-source text: the `package` line the class's own name states, the declaration, the
/// fields in the requested projection order, the members, and the class file's own shortfall where
/// there is one. A supplied initializer order is a complete permutation prepared only after a full
/// class-level proof and atomic expression emission.
///
/// The `package` statement is the one thing written above the class: it is the package
/// [`crate::names::class_package_name`] reads off `this_class`, and a name with no `/` states
/// none — the default package, which source spells with no statement at all. It is a statement about
/// that one name and not about the directory the class was found in, which no read of this
/// presentation established.
/// Borrowed root class declaration, physical members, and optional staged member texts.
#[derive(Clone, Copy)]
pub struct RootClassMembers<'a> {
    pub declaration: &'a ClassSourceDeclaration,
    pub fields: &'a [ClassSourceField],
    pub field_texts: &'a [MemberFamilyMethodText],
    pub methods: &'a [ClassSourceMethod],
    pub method_texts: &'a [MemberFamilyMethodText],
}

pub fn source_text(
    declaration: &ClassSourceDeclaration,
    fields: &[ClassSourceField],
    methods: &[ClassSourceMethod],
    context: &ClassSourceTextContext<'_>,
) -> WrittenRoot {
    source_text_with_member(
        RootClassMembers {
            declaration,
            fields,
            field_texts: &[],
            methods,
            method_texts: &[],
        },
        context,
        None,
        RootNestedDeclarations::Siblings(&[]),
        &[],
        None,
    )
    .expect("ordinary class writer has no derived ranges to translate")
}

/// The ordinary root render together with the body positions that same writer recorded.
/// `None` is the source-target refusal, which returns before any member is placed.
pub fn source_text_layout(
    declaration: &ClassSourceDeclaration,
    fields: &[ClassSourceField],
    methods: &[ClassSourceMethod],
    context: &ClassSourceTextContext<'_>,
) -> (String, std::ops::Range<usize>, Option<RecordedRootBody>) {
    let mut body = RecordedRootBody::default();
    let WrittenRoot {
        text,
        nested_group: group,
        header_range,
        ..
    } = source_text_with_member(
        RootClassMembers {
            declaration,
            fields,
            field_texts: &[],
            methods,
            method_texts: &[],
        },
        context,
        None,
        RootNestedDeclarations::Siblings(&[]),
        &[],
        Some(&mut |position| body.observe(position)),
    )
    .expect("ordinary class writer has no derived ranges to translate");
    body.header = (!header_range.is_empty()).then_some(header_range);
    let recorded = body.before_methods.is_some().then_some(body);
    (text, group, recorded)
}

/// The same assembly with any number of sibling nested declarations: the fold's children are
/// appended in the order the caller states (the root's own `InnerClasses` row order), one
/// blank line apart, before the unit's closing brace. The hidden methods are root members a
/// fold proved synthetic (the javac access bridges); each keeps a derived record anchored on
/// the header its omission hides beside. The range is that writer's nested-class group: it
/// covers every nested declaration and the separators between them, up to the root's closing
/// brace. This helper passes no optional narrow member, so the group is the tail after the root
/// body. `None` is the root writer refusing the unit, including a folded sibling it cannot spell;
/// that refusal publishes no text and no map. A successful write is the writer's own `WrittenRoot`:
/// the map stays bound to that text.
pub fn source_text_with_nested_declarations(
    root: RootClassMembers<'_>,
    context: &ClassSourceTextContext<'_>,
    nested: RootNestedDeclarations<'_>,
    hidden: &[HiddenFoldMethod],
    body: Option<&mut RecordedRootBody>,
) -> Option<WrittenRoot> {
    let render = |record: Option<&mut dyn FnMut(crate::class_unit::RootBodyPosition)>| {
        source_text_with_member(root, context, None, nested, hidden, record)
    };
    if let Some(body) = body {
        let mut record = |position| body.observe(position);
        let written = render(Some(&mut record))?;
        body.header = (!written.header_range.is_empty()).then_some(written.header_range.clone());
        Some(written)
    } else {
        render(None)
    }
}

/// The ordered local edits that turn the published root into the nested-enum staged unit: one
/// replacement per visible root method row the proof re-spelled, in the writer's own order and
/// separator excluded, then the child as one trailing insertion at the same writer's nested-group
/// cursor. [`NestedEnumRootEdits::OutsideProjection`] is a baseline that is not the published root,
/// or a staged row the writer does not place — placing it anywhere else would inject a method the
/// writer never emitted. A source-target refusal places no member at all, so it states no edit even
/// when rows were staged. The enum chain is spelled before any edit is recorded;
/// [`NestedEnumRootEdits::Unrendered`] means a level of that chain could not be spelled.
pub fn nested_enum_root_local_edits(
    declaration: &ClassSourceDeclaration,
    fields: &[ClassSourceField],
    methods: &[ClassSourceMethod],
    context: &ClassSourceTextContext<'_>,
    root_text: &str,
    root_methods: Vec<MemberFamilyMethodText>,
    nested: &PreparedNestedEnumMember<'_>,
) -> NestedEnumRootEdits {
    let Some(nested) = render_nested_enum_member(nested) else {
        return NestedEnumRootEdits::Unrendered;
    };
    let (baseline, group, body) = source_text_layout(declaration, fields, methods, context);
    if baseline != root_text {
        return NestedEnumRootEdits::OutsideProjection;
    }
    let Some(body) = body else {
        return NestedEnumRootEdits::Edits(Vec::new());
    };
    let mut staged: std::collections::BTreeMap<u64, MemberFamilyMethodText> = root_methods
        .into_iter()
        .map(|text| (text.index, text))
        .collect();
    let mut edits = Vec::new();
    for (index, old) in &body.methods {
        let Some(text) = staged.remove(index) else {
            continue;
        };
        edits.push(crate::class_unit::plan::LocalSourceEdit {
            old: old.clone(),
            text: text.text,
            derived: text.derived,
        });
    }
    if !staged.is_empty() {
        return NestedEnumRootEdits::OutsideProjection;
    }
    // The child follows what the root's own body placed, exactly as the root writer's nested group
    // does: one leading newline iff an item was written, then the child's own bytes.
    let mut text = String::new();
    let mut derived = Vec::new();
    crate::class_unit::append_nested_class(
        &mut text,
        !body.fields.is_empty() || !body.methods.is_empty(),
        &nested.text,
        nested.derived,
        &mut derived,
    );
    edits.push(crate::class_unit::plan::LocalSourceEdit {
        old: group.start..group.start,
        text,
        derived,
    });
    NestedEnumRootEdits::Edits(edits)
}

/// Why a nested-enum slice did not publish local edits. Callers keep the two existing refusal
/// sentences: an unspelled chain is not a root projection that landed outside the slice.
pub enum NestedEnumRootEdits {
    Edits(Vec<crate::class_unit::plan::LocalSourceEdit>),
    Unrendered,
    OutsideProjection,
}

/// Declaration ranges the root writer records for every visible method row, in one replay.
///
/// Replays with the report's first-pass `projection_inputs` (hidden fields, omitted methods,
/// staged member texts, markers, enum projection) so offsets align with `root.text` even after
/// first-pass projections such as `assert` hiding `$assertionsDisabled` and `<clinit>`.
pub fn replayed_method_declaration_ranges(
    root: &ClassSourceReport,
) -> Option<std::collections::HashMap<u64, std::ops::Range<usize>>> {
    let declaration = root.declaration.as_ref()?;
    let inputs = &root.projection_inputs;
    let context = ClassSourceTextContext {
        source_target: root.source_target,
        initializer_field_order: None,
        declared_methods: u64::try_from(root.methods.len()).ok()?,
        member_table: None,
        execution: &root.execution,
        enum_projection: inputs.enum_projection.as_ref(),
        array_helper_indices: (!inputs.omitted_methods.is_empty())
            .then_some(inputs.omitted_methods.as_slice()),
        member_texts: (!inputs.member_texts.is_empty()).then_some(inputs.member_texts.as_slice()),
        array_helper_markers: (!inputs.markers.is_empty()).then_some(inputs.markers.as_slice()),
        hidden_fields: (!inputs.hidden_fields.is_empty())
            .then_some(inputs.hidden_fields.as_slice()),
    };
    let mut ranges = std::collections::HashMap::new();
    let mut record = |position: crate::class_unit::RootBodyPosition| {
        if let crate::class_unit::RootBodyPosition::Method { index: row, range } = position {
            ranges.insert(row, range);
        }
    };
    let WrittenRoot { .. } = source_text_with_member(
        RootClassMembers {
            declaration,
            fields: &root.fields,
            field_texts: &[],
            methods: &root.methods,
            method_texts: &[],
        },
        &context,
        None,
        RootNestedDeclarations::Siblings(&[]),
        &[],
        Some(&mut record),
    )?;
    Some(ranges)
}

/// Declaration range the ordinary root writer records for method `index`.
/// One plain replay, and the range is returned even when that replay's unit is not the
/// published root — a trailing `<clinit>` the published text does not carry does not hide
/// the method row. `None` is a refused unit or a row the writer does not place.
pub fn replayed_method_declaration_range(
    root: &ClassSourceReport,
    index: u64,
) -> Option<std::ops::Range<usize>> {
    let (mut ranges, _text) = replay_plain_root_methods(root)?;
    ranges.remove(&index)
}

/// The root method's declaration range in the published root text itself: one plain replay of
/// the same writer pass that renders the root, recording the physical method rows,
/// then byte-for-byte compared against the published root. `None` refuses the projection when
/// the replayed unit differs, including when the method row itself was recorded.
pub fn source_range_for_method_projection(
    root: &ClassSourceReport,
    index: u64,
) -> Option<std::ops::Range<usize>> {
    let (mut ranges, text) = replay_plain_root_methods(root)?;
    (text == root.text).then(|| ranges.remove(&index)).flatten()
}

/// The plain root replay all method-range readers share. Every visible table row `index` is unique
/// by construction. `None` is a refused unit; the text is the unit that replay wrote, still
/// unchecked against the published root.
fn replay_plain_root_methods(
    root: &ClassSourceReport,
) -> Option<(
    std::collections::HashMap<u64, std::ops::Range<usize>>,
    String,
)> {
    let declaration = root.declaration.as_ref()?;
    let context = ClassSourceTextContext::for_method_projection(root)?;
    let mut ranges = std::collections::HashMap::new();
    let mut record = |position: crate::class_unit::RootBodyPosition| {
        if let crate::class_unit::RootBodyPosition::Method { index: row, range } = position {
            ranges.insert(row, range);
        }
    };
    let WrittenRoot { text, .. } = source_text_with_member(
        RootClassMembers {
            declaration,
            fields: &root.fields,
            field_texts: &[],
            methods: &root.methods,
            method_texts: &[],
        },
        &context,
        None,
        RootNestedDeclarations::Siblings(&[]),
        &[],
        Some(&mut record),
    )?;
    Some((ranges, text))
}

/// The ordered local edits that turn the published root into the staged method projection: one
/// replacement per staged method at the physical row the ordinary writer states for it, in the
/// writer's own order and with the blank-line separators left outside every range. `None` is a
/// baseline that is not the published root, or a staged method row the writer does not place —
/// placing it anywhere else would inject a method the writer never emitted. A source-target
/// refusal places no member at all, so it states no edit either.
///
/// The derived spans stay in each edit's own text, the coordinates the projection's evidence was
/// read in; the plan validates them there and shifts them when it places the group.
pub fn method_projection_local_edits(
    root: &ClassSourceReport,
    method_texts: Vec<MemberFamilyMethodText>,
) -> Option<Vec<(u64, crate::class_unit::plan::LocalSourceEdit)>> {
    let declaration = root.declaration.as_ref()?;
    let context = ClassSourceTextContext::for_method_projection(root)?;
    let (baseline, _, body) =
        source_text_layout(declaration, &root.fields, &root.methods, &context);
    if baseline != root.text {
        return None;
    }
    let body = body?;
    let mut staged: std::collections::BTreeMap<u64, MemberFamilyMethodText> = method_texts
        .into_iter()
        .map(|text| (text.index, text))
        .collect();
    let mut edits = Vec::new();
    for (index, old) in &body.methods {
        let Some(text) = staged.remove(index) else {
            continue;
        };
        edits.push((
            *index,
            crate::class_unit::plan::LocalSourceEdit {
                old: old.clone(),
                text: text.text,
                derived: text.derived,
            },
        ));
    }
    if !staged.is_empty() {
        return None;
    }
    Some(edits)
}

/// A family source unit is assembled from physical member records, with only certified body
/// replacements and the one certified capture field omitted. No physical report is mutated.
pub(crate) struct MemberFamilyTextProjection<'a> {
    pub(crate) relation: &'a ClassSourceMemberRelation,
    pub(crate) child: &'a ClassSourceReport,
    pub(crate) capture: Option<&'a MemberCaptureProof>,
    pub(crate) static_target: Option<&'a crate::report::StaticMemberTargetInput>,
    pub(crate) generic_static: Option<&'a GenericStaticMemberText>,
    /// The root rows this projection stages. They are owned because a narrow writer that states
    /// its unit as local edits consumes each staged text and its anchors into its own edit.
    pub(crate) root_methods: Vec<MemberFamilyMethodText>,
    pub(crate) child_methods: &'a [MemberFamilyMethodText],
    pub(crate) outer_super_bridges: &'a [OuterSuperBridgeClosureProof],
}

pub struct GenericStaticMemberText {
    pub field_index: u64,
    pub field_declaration: String,
    pub bridge: PhysicalMethodId,
    pub bridge_invoke_bci: u32,
}

#[derive(Clone)]
pub struct MemberFamilyMethodText {
    pub index: u64,
    pub text: String,
    /// Ranges in `text`, translated by the family writer when it appends the method.
    pub derived: Vec<MemberFamilyDerivedProjection>,
}

pub use crate::class_unit::model::NestedClassSourceText;
use crate::class_unit::model::{
    FoldedMemberProjectedField, FoldedMemberUnit, MethodDeclaration, NarrowMemberField,
    NarrowMemberGenericStatic, NarrowMemberHeaderFacts, NarrowMemberMethod,
    NarrowMemberStagedMethod, NarrowMemberUnit, NestedEnumField, NestedEnumMethod,
    NestedEnumStagedMethod, NestedEnumUnit, PhysicalFieldDeclaration, RootNestedDeclarations,
    SlotDisposition,
};

/// One root method a member fold omits from the assembled unit — a proved javac access bridge —
/// with the anchors its hidden declaration records.
pub struct HiddenFoldMethod {
    pub index: u64,
    pub anchors: Vec<MemberFamilyPhysicalAnchor>,
}

/// Translate one exact, single-line recovery span through this writer's artifact placement.
/// The equality check catches any drift in the envelope/statements indentation contract.
pub fn member_family_recovered_span(
    method: &ClassSourceMethod,
    recovery: &RecoveryReport,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    member_family_recovered_span_with_declaration(method, recovery, None, start, end)
}

/// The span mapping of [`member_family_recovered_method_text_with_declaration`]: the same
/// declaration override, so a fold's declaration rewrite moves the spans it publishes by exactly
/// the bytes that rewrite changed.
pub fn member_family_recovered_span_with_declaration(
    method: &ClassSourceMethod,
    recovery: &RecoveryReport,
    declaration_override: Option<&str>,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let declaration = declaration_override.unwrap_or(method.declaration.as_ref()?);
    let body = artifact(&recovery.text)?;
    let source = recovery.text.get(start..end)?;
    if source.is_empty() || source.contains('\n') {
        return None;
    }
    let annotations = method
        .annotations
        .uses
        .iter()
        .map(|annotation| 4 + annotation.len() + 1)
        .sum::<usize>();
    let marker_len = if method.has_only_explanation_marker() {
        0
    } else {
        method
            .markers
            .iter()
            .map(|marker| indent(&format!("{marker}\n"), 2).len())
            .sum()
    };
    let block_prefix = annotations + format!("    {declaration} {{\n").len() + marker_len;
    let mapped = placed_artifact_span(&body, start, end, block_prefix)?;
    let text = member_family_recovered_method_text_with_declaration(
        method,
        recovery,
        declaration_override,
    )?;
    (text.get(mapped.0..mapped.1)? == source).then_some(mapped)
}

pub fn member_family_recovered_method_text(
    method: &ClassSourceMethod,
    recovery: &RecoveryReport,
) -> Option<String> {
    member_family_recovered_method_text_with_declaration(method, recovery, None)
}

/// The same reassembly with one projection's own spelling of the declaration: a family fold that
/// renders a nested declaration in this text rewrites the member's declaration line to the source
/// name of the class it folds ([`Self::declaration`]), and both the text and every span the
/// projection publishes have to be computed against that same line or the two drift apart.
pub fn member_family_recovered_method_text_with_declaration(
    method: &ClassSourceMethod,
    recovery: &RecoveryReport,
    declaration_override: Option<&str>,
) -> Option<String> {
    let declaration = declaration_override.unwrap_or(method.declaration.as_ref()?);
    let body = artifact(&recovery.text)?;
    let markers = if method.has_only_explanation_marker() {
        &[][..]
    } else {
        method.markers.as_slice()
    };
    Some(prefix_method_annotations(
        block_member(declaration, Placed::Block(body), markers),
        &method.annotations,
    ))
}

/// One narrow member-family source.
///
/// `Local` is the ordinary unit as ordered local edits over the published root: one replacement per
/// staged root row at the range that root's own writer recorded for it, then the child as a final
/// insertion in the local buffer [`crate::class_unit::append_nested_class`] writes, at the
/// replayed nested-group cursor. Every byte outside those ranges is the published root verbatim.
/// `Paired` is the unit two renders of one writer produced: the staged text, every span that writer
/// recorded in it, and the offsets it moved. Those are the evidence the broad member fold states,
/// so both arrive at one placement; the variant therefore describes the evidence, not a choice
/// about where the unit is placed.
pub enum NarrowMemberSource {
    Local {
        edits: Vec<crate::class_unit::plan::LocalSourceEdit>,
    },
    Paired {
        text: String,
        derived: Vec<MemberFamilyDerivedProjection>,
        paired_spans: Vec<crate::class_unit::plan::PairedSpan>,
    },
}

impl NarrowMemberSource {
    /// The candidate length a projection charges: the published root with each local edit's old
    /// width swapped for its own text, or the staged text when the root itself was rewritten.
    pub fn candidate_len(&self, root_text: &str) -> usize {
        match self {
            Self::Local { edits } => edits.iter().fold(root_text.len(), |len, edit| {
                len - (edit.old.end - edit.old.start) + edit.text.len()
            }),
            Self::Paired { text, .. } => text.len(),
        }
    }

    /// Whether any logical line of the candidate satisfies `predicate`.
    ///
    /// A local candidate is the published root with each edit's own range swapped for that edit's
    /// text, so it is read the same way: every old gap between two edits, then that edit's text.
    /// The writer places each emitting method on a line boundary and ends its text in a newline,
    /// the child buffer it composes ends in `}\n`, and the gaps it writes between members keep
    /// those boundaries, so the chunks in order carry exactly the candidate's logical lines
    /// without the candidate ever being built.
    pub fn any_candidate_line(
        &self,
        root_text: &str,
        mut predicate: impl FnMut(&str) -> bool,
    ) -> bool {
        match self {
            Self::Local { edits } => {
                let mut cursor = 0;
                for edit in edits {
                    if root_text[cursor..edit.old.start]
                        .lines()
                        .any(&mut predicate)
                        || edit.text.lines().any(&mut predicate)
                    {
                        return true;
                    }
                    cursor = edit.old.end;
                }
                root_text[cursor..].lines().any(predicate)
            }
            Self::Paired { text, .. } => text.lines().any(predicate),
        }
    }
}

/// A family source unit is assembled from physical member records, with only certified body
/// replacements and the one certified capture field omitted. No physical report is mutated.
///
/// A projection that removes no outer-super bridge and re-emits no root hidden assert field states
/// its unit as local edits over the replayed root: one replacement per staged root row at the range
/// that root's writer recorded, then the child. Two folds take the two full renders below and state
/// the paired unit those renders prove: hiding an outer-super bridge moves the separators around
/// the row it omits, and the root assert projection anchors a span outside any member range.
pub(crate) fn member_family_source_text(
    root: &ClassSourceReport,
    member: MemberFamilyTextProjection<'_>,
) -> Option<NarrowMemberSource> {
    let declaration = root.declaration.as_ref()?;
    let child_declaration = member.child.declaration.as_ref()?;
    let capture_field = member.capture.and_then(|capture| {
        member
            .child
            .fields
            .iter()
            .find(|field| field.item.index == capture.field_index)
    });
    if root.class != member.relation.root
        || member.child.class != member.relation.child
        || (member.capture.is_some() && capture_field.is_none())
        || member.capture.is_some_and(|capture| capture.constructor.owner != member.child.class)
        // A regenerated capture field cannot preserve extra physical modifiers.
        || capture_field.is_some_and(|field| field.item.access_flags != (ACC_FINAL | 0x1000)
            || !field.annotations.attributes.is_empty()
            || !field.type_annotations.attributes.is_empty())
        || !is_java_identifier(&member.relation.simple_name)
        || (member.generic_static.is_none() && (child_declaration.generic_signature.is_some()
            || child_declaration.generic_refusal.is_some()))
        || !child_declaration.annotation_refusals.is_empty()
        || (member.capture.is_some() && member.relation.access_flags & ACC_STATIC != 0)
        || (member.capture.is_none() && (member.relation.access_flags & ACC_STATIC == 0
            || (member.static_target.is_none_or(|target| target.definition != member.child.class)
                && member.generic_static.is_none())
            || (member.generic_static.is_none() && !member.child.fields.is_empty())))
        || child_declaration.item.declaration.access_flags
            & (ACC_INTERFACE | ACC_ENUM | ACC_ANNOTATION)
            != 0
        || member.child.fields.iter().any(|field| {
            Some(field.item.index) != member.capture.map(|capture| capture.field_index) && field.declaration.is_none()
        })
        || member.outer_super_bridges.iter().any(|closed| {
            closed.calls.is_empty()
                || root
                    .methods
                    .iter()
                    .filter(|method| method.item.identity == closed.bridge.bridge)
                    .count()
                    != 1
                || closed
                    .calls
                    .iter()
                    .any(|call| call.caller.owner != member.child.class || call.bridge != closed.bridge)
        })
        || member.outer_super_bridges.iter().enumerate().any(|(index, closed)| {
            member.outer_super_bridges[index + 1..]
                .iter()
                .any(|other| other.bridge.bridge == closed.bridge.bridge)
        })
    {
        return None;
    }
    // The staged member texts stay out of this rebuild deliberately: a first pass that staged
    // them (a lambda companion rewrite) keeps its pre-existing refusal here, and the assert
    // projection — which refuses beside any staged text — never adds one. The omitted-member and
    // hidden-field channels enter only for a class the assert projection itself staged (one
    // with hidden fields), so every other first pass keeps exactly the equality it had; the
    // replay below therefore reproduces the published root, and the hidden fields and omitted
    // members it carries are the root's own rendering, not a rewrite by this projection.
    let assert_projected = !root.projection_inputs.hidden_fields.is_empty();
    let context = ClassSourceTextContext {
        source_target: root.source_target,
        initializer_field_order: None,
        declared_methods: root.methods.len() as u64,
        member_table: None,
        execution: &root.execution,
        enum_projection: None,
        array_helper_indices: assert_projected
            .then_some(&root.projection_inputs.omitted_methods[..]),
        member_texts: None,
        array_helper_markers: None,
        hidden_fields: assert_projected.then_some(&root.projection_inputs.hidden_fields[..]),
    };
    // The whole unit's derived count: one record the family states for itself, plus every span
    // the staged rows of both sides carry.
    let expected_derived = 1
        + usize::from(member.capture.is_none())
        + 3 * usize::from(member.generic_static.is_some())
        + member.outer_super_bridges.len()
        + root.projection_inputs.hidden_fields.len()
        + member.child.projection_inputs.hidden_fields.len()
        + member
            .root_methods
            .iter()
            .map(|method| method.derived.len())
            .sum::<usize>()
        + member
            .child_methods
            .iter()
            .map(|method| method.derived.len())
            .sum::<usize>();
    // Every published range is nonempty, anchored, and inside the text it was read in.
    let derived_ok = |text: &str, derived: &[MemberFamilyDerivedProjection]| {
        derived.iter().all(|entry| {
            entry.start < entry.end
                && text.get(entry.start..entry.end).is_some()
                && !entry.anchors.is_empty()
        })
    };
    // A root this projection removes no member from keeps the published bytes: each staged root
    // row is one local replacement at the range the root's own writer recorded for it, and the
    // child is one final insertion at the replayed group cursor. Two folds still keep the two full
    // renders below: hiding an outer-super bridge moves the separators around the row it omits,
    // and the root assert projection anchors a span outside any member range.
    if member.outer_super_bridges.is_empty() && root.projection_inputs.hidden_fields.is_empty() {
        let (replay, group, body) =
            source_text_layout(declaration, &root.fields, &root.methods, &context);
        if replay != root.text {
            return None;
        }
        // A source-target refusal records no body: no member is placed there, so the projection
        // states no edit at all.
        let body = body?;
        let has_body = !body.fields.is_empty() || !body.methods.is_empty();
        let (child_text, child_derived) = {
            let prepared = prepared_narrow_member(&member);
            let NestedClassSourceText { text, derived } =
                crate::class_unit::render_narrow_member_unit(prepared.unit())?;
            (text, derived)
        };
        let mut staged: std::collections::BTreeMap<u64, MemberFamilyMethodText> = member
            .root_methods
            .into_iter()
            .map(|text| (text.index, text))
            .collect();
        let mut edits = Vec::new();
        // The writer's own emission order, and the range it records for a row is that method's
        // text alone: the blank-line separator before a member stays outside every range.
        for (index, old) in &body.methods {
            let Some(text) = staged.remove(index) else {
                continue;
            };
            // A row staged with the bytes the baseline already holds states no replacement of its
            // own; only a derived span, which the baseline does not carry, needs one.
            if text.derived.is_empty() && root.text.get(old.clone()) == Some(text.text.as_str()) {
                continue;
            }
            edits.push(crate::class_unit::plan::LocalSourceEdit {
                old: old.clone(),
                text: text.text,
                derived: text.derived,
            });
        }
        // One-to-one: every staged row found the physical row this writer places, so no staged
        // method is injected beside one the writer never emitted.
        if !staged.is_empty() {
            return None;
        }
        let mut text = String::new();
        let mut derived = Vec::new();
        crate::class_unit::append_nested_class(
            &mut text,
            has_body,
            &child_text,
            child_derived,
            &mut derived,
        );
        edits.push(crate::class_unit::plan::LocalSourceEdit {
            old: group.start..group.start,
            text,
            derived,
        });
        let total_derived = edits.iter().map(|edit| edit.derived.len()).sum::<usize>();
        if total_derived != expected_derived
            || !edits
                .iter()
                .all(|edit| derived_ok(&edit.text, &edit.derived))
        {
            return None;
        }
        return Some(NarrowMemberSource::Local { edits });
    }
    // Both renders are recorded method by method, in emission order, so the staged one pairs
    // spans by physical table row against the replay without searching either text. A render
    // that moves no root method and omits no bridge needs no inventory: its only span is the
    // child group.
    let record = !member.root_methods.is_empty() || !member.outer_super_bridges.is_empty();
    let mut baseline_methods = Vec::new();
    let mut record_baseline = |position: crate::class_unit::RootBodyPosition| {
        let crate::class_unit::RootBodyPosition::Method { index, range } = position else {
            return;
        };
        baseline_methods.push((index, range));
    };
    let WrittenRoot {
        text: baseline,
        nested_group: baseline_group,
        ..
    } = source_text_with_member(
        RootClassMembers {
            declaration,
            fields: &root.fields,
            field_texts: &[],
            methods: &root.methods,
            method_texts: &[],
        },
        &context,
        None,
        RootNestedDeclarations::Siblings(&[]),
        &[],
        record.then_some(&mut record_baseline as &mut dyn FnMut(_)),
    )?;
    if baseline != root.text {
        return None;
    }
    // The writer's range covers the nested-class group: the cursor before the optional member
    // through the last child declaration, up to the root's closing brace. It is one insertion
    // into the replayed root at the baseline cursor, beside the spans of the root text the
    // staged render moved: each staged root method, and each run of outer super bridges omitted.
    let mut staged_methods = Vec::new();
    let mut record_staged = |position: crate::class_unit::RootBodyPosition| {
        let crate::class_unit::RootBodyPosition::Method { index, range } = position else {
            return;
        };
        staged_methods.push((index, range));
    };
    let WrittenRoot {
        text,
        nested_group: group,
        map,
        ..
    } = source_text_with_member(
        RootClassMembers {
            declaration,
            fields: &root.fields,
            field_texts: &[],
            methods: &root.methods,
            method_texts: &[],
        },
        &context,
        Some(&member),
        RootNestedDeclarations::Siblings(&[]),
        &[],
        record.then_some(&mut record_staged as &mut dyn FnMut(_)),
    )?;
    let derived = map.records();
    // Baseline methods may also publish one body-origin record per placed recovery segment.
    // Those records are not part of the count the family stated for its own spans.
    let family_derived = derived
        .iter()
        .filter(|entry| entry.kind != MemberFamilyDerivedKind::MethodBodyOrigin)
        .count();
    if family_derived != expected_derived || !derived_ok(&text, derived) {
        return None;
    }
    let paired_spans = member_family_paired_spans(
        &member.root_methods,
        &baseline_methods,
        &staged_methods,
        baseline_group.start,
        &group,
        None,
    );
    // These two layouts state their unit as the pair the renders prove: the staged text, every
    // span the writer recorded in it, and the offsets it moved. The bridge and assert origins
    // arrive as one leading run in the writer's own order — the omitted outer-super bridges, then
    // the hidden root assert-switch fields — ahead of the member spans, and the ledger reads them
    // in this order against the composed bytes.
    Some(NarrowMemberSource::Paired {
        text,
        derived: map.records().to_vec(),
        paired_spans,
    })
}

/// One root render's visible member ranges. `before_methods` is absent only when the writer
/// returned the source-target refusal before placing a body.
#[derive(Default)]
pub struct RecordedRootBody {
    pub header: Option<std::ops::Range<usize>>,
    pub fields: Vec<(u64, std::ops::Range<usize>)>,
    pub methods: Vec<(u64, std::ops::Range<usize>)>,
    before_methods: Option<usize>,
}

impl RecordedRootBody {
    fn observe(&mut self, position: crate::class_unit::RootBodyPosition) {
        match position {
            crate::class_unit::RootBodyPosition::Field { index, range } => {
                self.fields.push((index, range));
            }
            crate::class_unit::RootBodyPosition::Method { index, range } => {
                self.methods.push((index, range));
            }
            crate::class_unit::RootBodyPosition::BeforeMethods(cursor) => {
                self.before_methods = Some(cursor);
            }
        }
    }
}

/// Rendered root source paired with the writer's recorded body positions.
#[derive(Clone, Copy)]
pub struct RecordedRootSnapshot<'a> {
    pub text: &'a str,
    pub body: &'a RecordedRootBody,
}

/// Paired spans for one broad member fold: changed staged fields in emission order, then the
/// narrow method merge (hidden methods included), then the nested group that merge already
/// appends. A source-target refusal on either render records nothing.
pub fn member_fold_writer_spans(
    baseline: RecordedRootSnapshot<'_>,
    staged: RecordedRootSnapshot<'_>,
    staged_fields: &[MemberFamilyMethodText],
    staged_methods: &[MemberFamilyMethodText],
    baseline_group_start: usize,
    group: &std::ops::Range<usize>,
) -> Vec<crate::class_unit::plan::PairedSpan> {
    let RecordedRootSnapshot {
        text: baseline_text,
        body: baseline,
    } = baseline;
    let RecordedRootSnapshot {
        text: staged_text,
        body: staged,
    } = staged;
    let (Some(old_before), Some(new_before)) = (baseline.before_methods, staged.before_methods)
    else {
        return Vec::new();
    };
    let changed_fields: std::collections::HashSet<u64> =
        staged_fields.iter().map(|field| field.index).collect();
    let staged_fields_at: std::collections::HashMap<u64, &std::ops::Range<usize>> = staged
        .fields
        .iter()
        .map(|(index, range)| (*index, range))
        .collect();
    let mut paired = Vec::new();
    if let (Some(old_header), Some(new_header)) = (&baseline.header, &staged.header)
        && baseline_text.get(old_header.clone()) != staged_text.get(new_header.clone())
    {
        paired.push(crate::class_unit::plan::PairedSpan {
            old: old_header.clone(),
            new: new_header.clone(),
        });
    }
    for (index, old) in &baseline.fields {
        if !changed_fields.contains(index) {
            continue;
        }
        let Some(new) = staged_fields_at.get(index) else {
            continue;
        };
        if baseline_text.get(old.clone()) == staged_text.get((*new).clone()) {
            continue;
        }
        paired.push(crate::class_unit::plan::PairedSpan {
            old: old.clone(),
            new: (*new).clone(),
        });
    }
    paired.extend(member_family_paired_spans(
        staged_methods,
        &baseline.methods,
        &staged.methods,
        baseline_group_start,
        group,
        Some((old_before, new_before)),
    ));
    paired
}

/// The paired spans of one narrow member-family render over its exact baseline replay, in
/// emission order.
///
/// Both renders show the root's methods from one ordered iterator, so the recorded rows merge
/// monotonically by physical table index. A row both show and the projection rewrote pairs its
/// two declaration ranges. A row only the baseline shows (a hidden outer super bridge) opens or
/// extends a run; the run closes when the next survivor arrives, before that survivor's own
/// pair. A run after a survivor covers the survivor's baseline end through the last omitted
/// row's end — the exact removed text with its separators — and is empty at the survivor's
/// staged end, which keeps the next method's separator. A run with no survivor before it covers
/// the first omitted row's start through the next survivor's baseline start, empty at that
/// survivor's staged start, so the header, fields and first separator stay verbatim. When no
/// row survives, the run is the cursor before any method through the baseline group cursor,
/// empty at the staged cursor before methods. Callers that kept the field prefix verbatim pass
/// `None` and both cursors are the staged group start; a fold whose field rewrite moved that
/// cursor passes the two recorded cursors. The child group is one insertion at the baseline
/// group cursor. Ranges never overlap; the plan still verifies every byte outside them.
fn member_family_paired_spans(
    root_methods: &[MemberFamilyMethodText],
    baseline_methods: &[(u64, std::ops::Range<usize>)],
    staged_methods: &[(u64, std::ops::Range<usize>)],
    baseline_group_start: usize,
    group: &std::ops::Range<usize>,
    before_methods_when_none: Option<(usize, usize)>,
) -> Vec<crate::class_unit::plan::PairedSpan> {
    use crate::class_unit::plan::PairedSpan;
    let rewritten: std::collections::HashSet<u64> =
        root_methods.iter().map(|method| method.index).collect();
    let mut paired = Vec::new();
    // The run of omitted rows still open, and the survivor before it: its baseline end and its
    // staged end.
    let mut omitted: Option<std::ops::Range<usize>> = None;
    let mut survivor: Option<(usize, usize)> = None;
    let close_run = |omitted: std::ops::Range<usize>,
                     survivor: Option<(usize, usize)>,
                     next: Option<(usize, usize)>,
                     paired: &mut Vec<PairedSpan>| {
        paired.push(match (survivor, next) {
            (Some((old_end, staged_end)), _) => PairedSpan {
                old: old_end..omitted.end,
                new: staged_end..staged_end,
            },
            (None, Some((next_old_start, next_staged_start))) => PairedSpan {
                old: omitted.start..next_old_start,
                new: next_staged_start..next_staged_start,
            },
            (None, None) => {
                let (old_start, new_at) =
                    before_methods_when_none.unwrap_or((group.start, group.start));
                PairedSpan {
                    old: old_start..baseline_group_start,
                    new: new_at..new_at,
                }
            }
        });
    };
    let mut staged = staged_methods.iter();
    let mut next_staged = staged.next();
    for (index, old) in baseline_methods {
        match next_staged {
            Some((staged_index, new)) if staged_index == index => {
                if let Some(run) = omitted.take() {
                    close_run(run, survivor, Some((old.start, new.start)), &mut paired);
                }
                if rewritten.contains(index) {
                    paired.push(PairedSpan {
                        old: old.clone(),
                        new: new.clone(),
                    });
                }
                survivor = Some((old.end, new.end));
                next_staged = staged.next();
            }
            _ => {
                omitted = Some(match omitted {
                    Some(run) => run.start..old.end,
                    None => old.start..old.end,
                });
            }
        }
    }
    if let Some(run) = omitted.take() {
        close_run(run, survivor, None, &mut paired);
    }
    paired.push(PairedSpan {
        old: baseline_group_start..baseline_group_start,
        new: group.clone(),
    });
    paired
}

/// The local insertion of the two separately proved declaration-only children.
/// The physical root remains the equality baseline, and neither child's text is published alone.
/// `nested_group` is the empty cursor `at..at` where the same writer would have appended both
/// declarations. The map is bound to this local text; a bind failure publishes none of it.
pub fn declaration_pair_source_insertion(
    root: &ClassSourceReport,
    members: &[ClassSourceMemberChild; 2],
) -> Option<WrittenRoot> {
    let declaration = root.declaration.as_ref()?;
    // The same retained-input equality as the narrow writer: the pair composes the physical root
    // the assert projection staged (omitted members and hidden fields included), while every
    // other first pass — staged member texts among them — keeps the refusal it had.
    let assert_projected = !root.projection_inputs.hidden_fields.is_empty();
    let context = ClassSourceTextContext {
        source_target: root.source_target,
        initializer_field_order: None,
        declared_methods: root.methods.len() as u64,
        member_table: None,
        execution: &root.execution,
        enum_projection: None,
        array_helper_indices: assert_projected
            .then_some(&root.projection_inputs.omitted_methods[..]),
        member_texts: None,
        array_helper_markers: None,
        hidden_fields: assert_projected.then_some(&root.projection_inputs.hidden_fields[..]),
    };
    let (replay, group, body) =
        source_text_layout(declaration, &root.fields, &root.methods, &context);
    if replay != root.text {
        return None;
    }
    // A source-target refusal returns before the body. The old assembly then recorded no derived
    // ranges, and it required exactly six, so that stop still refuses.
    let body = body?;
    let has_body = !body.fields.is_empty() || !body.methods.is_empty();
    // Each child is one narrow member unit. A method's declaration span is the prefix this
    // text was written with — annotation lines, marker lines, then the indent on the
    // declaration line — not a search of `method.text`. Both units are rendered before either
    // text is appended, so a refusal publishes no half pair.
    let stage_methods = |member: &ClassSourceMemberChild| -> Option<Vec<MemberFamilyMethodText>> {
        if member.relation.root != root.class || member.relation.child != member.child.class {
            return None;
        }
        let mut methods = Vec::new();
        for method in &member.child.methods {
            let mut derived = Vec::new();
            if method.item.identity.name.0 != b"<init>" {
                let declaration = method.declaration.as_ref()?;
                let mut start = 0usize;
                for annotation in &method.annotations.uses {
                    start += 4 + annotation.len() + 1;
                }
                for marker in &method.markers {
                    start += indent(&format!("{marker}\n"), 1).len();
                }
                start += 4;
                let end = start + declaration.len();
                if method.text.get(start..end) != Some(declaration.as_str()) {
                    return None;
                }
                derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::MemberMethodDeclaration,
                    start,
                    end,
                    anchors: vec![MemberFamilyPhysicalAnchor::MethodSignature {
                        method: method.item.identity.clone(),
                    }],
                });
            }
            methods.push(MemberFamilyMethodText {
                index: method.item.index,
                text: method.text.clone(),
                derived,
            });
        }
        Some(methods)
    };
    let [first, second] = members;
    let first_methods = stage_methods(first)?;
    let second_methods = stage_methods(second)?;
    let first_projection = MemberFamilyTextProjection {
        relation: &first.relation,
        child: &first.child,
        capture: None,
        static_target: None,
        generic_static: None,
        root_methods: Vec::new(),
        child_methods: &first_methods,
        outer_super_bridges: &[],
    };
    let second_projection = MemberFamilyTextProjection {
        relation: &second.relation,
        child: &second.child,
        capture: None,
        static_target: None,
        generic_static: None,
        root_methods: Vec::new(),
        child_methods: &second_methods,
        outer_super_bridges: &[],
    };
    let first_member = prepared_narrow_member(&first_projection);
    let second_member = prepared_narrow_member(&second_projection);
    let rendered = [
        crate::class_unit::render_narrow_member_unit(first_member.unit())?,
        crate::class_unit::render_narrow_member_unit(second_member.unit())?,
    ];
    let mut text = String::new();
    let mut derived = Vec::new();
    crate::class_unit::append_declaration_pair(&mut text, has_body, rendered, &mut derived);
    if derived.len() != 6
        || derived.iter().any(|entry| {
            entry.start >= entry.end
                || text.get(entry.start..entry.end).is_none()
                || entry.anchors.is_empty()
        })
    {
        return None;
    }
    let map = ClassSourceMap::bind(&text, derived)?;
    let at = group.start;
    let written_bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
    Some(WrittenRoot {
        text,
        header_range: 0..0,
        nested_group: at..at,
        map,
        written_bytes,
    })
}

/// The caller's row buffer for one narrow member. The vecs own no text; they borrow the
/// projection for the one `write_root_class` call that renders them.
struct PreparedNarrowMember<'a> {
    simple_name: &'a str,
    access_flags: u16,
    header_facts: NarrowMemberHeaderFacts<'a>,
    old_name: &'a str,
    annotation_uses: &'a [String],
    child: &'a PhysicalDefinitionId,
    root: &'a PhysicalDefinitionId,
    capture_field_index: Option<u64>,
    generic_static: Option<NarrowMemberGenericStatic<'a>>,
    fields: Vec<NarrowMemberField<'a>>,
    methods: Vec<NarrowMemberMethod<'a>>,
    hidden_fields: &'a [u64],
    omitted_methods: &'a [u64],
    staged_methods: Vec<NarrowMemberStagedMethod<'a>>,
}

fn prepared_narrow_member<'a>(
    member: &'a MemberFamilyTextProjection<'a>,
) -> PreparedNarrowMember<'a> {
    let child = member.child;
    let declaration = child
        .declaration
        .as_ref()
        .expect("validated child declaration");
    let facts = &declaration.item.declaration;
    PreparedNarrowMember {
        simple_name: &member.relation.simple_name,
        access_flags: member.relation.access_flags,
        header_facts: NarrowMemberHeaderFacts {
            this_class: &facts.this_class,
            flags: facts.access_flags,
            super_class: facts.super_class.as_ref(),
            interfaces: &facts.interfaces,
        },
        old_name: &declaration.name,
        annotation_uses: &declaration.annotation_uses,
        child: &member.relation.child,
        root: &member.relation.root,
        capture_field_index: member.capture.map(|capture| capture.field_index),
        generic_static: member
            .generic_static
            .map(|generic| NarrowMemberGenericStatic {
                field_index: generic.field_index,
                declaration: generic.field_declaration.as_str(),
                bridge: &generic.bridge,
                invoke_bci: generic.bridge_invoke_bci,
            }),
        fields: child
            .fields
            .iter()
            .map(|field| NarrowMemberField {
                index: field.item.index,
                identity: &field.item.identity,
                annotations: field.annotations.uses.as_slice(),
                declaration: field.declaration.as_deref(),
                markers: field.markers.as_slice(),
            })
            .collect(),
        methods: child
            .methods
            .iter()
            .map(|method| NarrowMemberMethod {
                index: method.item.index,
                identity: &method.item.identity,
                text: method.text.as_str(),
            })
            .collect(),
        hidden_fields: &child.projection_inputs.hidden_fields,
        omitted_methods: &child.projection_inputs.omitted_methods,
        staged_methods: member
            .child_methods
            .iter()
            .map(|method| {
                let (index, declaration) = method_slot_projection(method);
                NarrowMemberStagedMethod { index, declaration }
            })
            .collect(),
    }
}

impl<'a> PreparedNarrowMember<'a> {
    fn unit(&self) -> NarrowMemberUnit<'_> {
        NarrowMemberUnit {
            simple_name: self.simple_name,
            access_flags: self.access_flags,
            header_facts: self.header_facts,
            old_name: self.old_name,
            annotation_uses: self.annotation_uses,
            child: self.child,
            root: self.root,
            capture_field_index: self.capture_field_index,
            generic_static: self.generic_static,
            fields: &self.fields,
            methods: &self.methods,
            hidden_fields: self.hidden_fields,
            omitted_methods: self.omitted_methods,
            staged_methods: &self.staged_methods,
        }
    }
}

fn source_text_with_member(
    root: RootClassMembers<'_>,
    context: &ClassSourceTextContext<'_>,
    member_family: Option<&MemberFamilyTextProjection<'_>>,
    nested_classes: RootNestedDeclarations<'_>,
    hidden_methods: &[HiddenFoldMethod],
    record_body: Option<&mut dyn FnMut(crate::class_unit::RootBodyPosition)>,
) -> Option<WrittenRoot> {
    let RootClassMembers {
        declaration,
        fields,
        field_texts,
        methods,
        method_texts,
    } = root;
    if let Some(refusal) = crate::declaration::source_unit_target_refusal(
        crate::declaration::SourceUnitTargetHeader {
            source_target: context.source_target,
            class_name: &declaration.item.declaration.this_class,
            class_flags: declaration.item.declaration.access_flags,
        },
        fields,
        methods,
        |method| {
            (
                method.item.access_flags,
                matches!(
                    method.item.body,
                    jarde_reader::model::MemberBodyEvidence::CodeAttribute { .. }
                ),
            )
        },
        |field| !field.type_annotations.attributes.is_empty(),
        |method| !method.type_annotations.attributes.is_empty(),
    ) {
        let end = refusal.len();
        let map = ClassSourceMap::bind(&refusal, Vec::new()).expect("an empty record list binds");
        let written_bytes = u64::try_from(end).unwrap_or(u64::MAX);
        return Some(WrittenRoot {
            text: refusal,
            header_range: 0..0,
            nested_group: end..end,
            map,
            written_bytes,
        });
    }
    let initializer_field_order = context.initializer_field_order;
    let declared_methods = context.declared_methods;
    let member_table = context.member_table;
    let execution = context.execution;
    let enum_projection = context.enum_projection;
    // Rows only. `write_root_class` renders the member before it records a root range, so a
    // spelling failure is still `None` with no partial root text and no derived or body record.
    let prepared_member = member_family.map(prepared_narrow_member);
    let member = prepared_member.as_ref().map(PreparedNarrowMember::unit);
    // The header origins in the order the writer binds them: the outer-super bridges the family
    // proved, then the access bridges the fold proved synthetic.
    let header_origins = member_family
        .into_iter()
        .flat_map(|member| member.outer_super_bridges)
        .map(|closed| {
            (
                MemberFamilyDerivedKind::HiddenOuterSuperBridge,
                vec![
                    MemberFamilyPhysicalAnchor::MethodPoint {
                        method: closed.bridge.bridge.clone(),
                        bci: closed.bridge.invoke_bci,
                    },
                    MemberFamilyPhysicalAnchor::OuterSuperTarget {
                        method: closed.bridge.target_method.clone(),
                        owner: closed.bridge.target_owner.clone(),
                        name: closed.bridge.target_name.clone(),
                        descriptor: closed.bridge.target_descriptor.clone(),
                    },
                ],
            )
        })
        .chain(hidden_methods.iter().map(|hidden| {
            (
                MemberFamilyDerivedKind::HiddenAccessBridge,
                hidden.anchors.clone(),
            )
        }));
    let physical_order;
    let field_order = if let Some(order) = initializer_field_order {
        order
    } else {
        physical_order = (0..fields.len()).collect::<Vec<_>>();
        &physical_order
    };
    use crate::class_unit::model::{
        EnumFieldProjections, PhysicalFieldDeclaration, ProjectedFieldDeclaration,
        RootFieldProjections, RootMethodProjections,
    };

    let field_projections = RootFieldProjections {
        enum_fields: enum_projection.map(|projection| EnumFieldProjections {
            constants: &projection.constant_field_indices,
            backing_field: projection.backing_field_index,
        }),
        assert_fields: context.hidden_fields.unwrap_or_default(),
    };
    let field_slots = field_order.iter().map(|&field_index| {
        let field = &fields[field_index];
        (
            field.item.index,
            field_projections.disposition(
                (field.item.index, &field.item.identity),
                &field.annotations.uses,
                PhysicalFieldDeclaration {
                    declaration: field.declaration.as_deref(),
                    markers: &field.markers,
                },
                field_texts.iter().map(|projected| {
                    (
                        projected.index,
                        ProjectedFieldDeclaration {
                            text: &projected.text,
                            derived: &projected.derived,
                        },
                    )
                }),
            ),
        )
    });
    let method_projections = RootMethodProjections {
        enum_methods: enum_projection,
        initializer_projected: initializer_field_order.is_some(),
        omitted_methods: context.array_helper_indices.unwrap_or_default(),
        member_texts: context.member_texts.unwrap_or_default(),
    };
    // Local ranges only. The writer shifts them by the method cursor. A method that already
    // has a member-family, staged, or `member_texts` declaration keeps that declaration.
    let body_origins = methods
        .iter()
        .map(recovered_body_origins)
        .collect::<Vec<_>>();
    // A member name the target cannot declare is written as its refusal alone, whatever
    // projection would otherwise place it; its physical row and table index are unchanged.
    let undeclared = methods
        .iter()
        .map(|method| {
            crate::declaration::undeclarable_method_name(
                context.source_target,
                &method.item.name.raw().0,
            )
            .map(|reason| {
                crate::class_unit::channels::source_proof::comment_member(&[format!(
                    "// jarde: source_target_refused: {reason}. The physical method record remains in this report."
                )])
            })
        })
        .collect::<Vec<_>>();
    let method_slots =
        methods
            .iter()
            .zip(&body_origins)
            .zip(&undeclared)
            .map(|((method, origins), refused)| {
                let disposition = method_projections.disposition(
                    (method.item.index, &method.item.identity, &method.text),
                    member_family
                        .into_iter()
                        .flat_map(|member| member.outer_super_bridges)
                        .map(|closed| &closed.bridge.bridge),
                    hidden_methods.iter().map(|hidden| hidden.index),
                    member_family
                        .into_iter()
                        .flat_map(|member| member.root_methods.iter())
                        .map(method_slot_projection),
                    method_texts.iter().map(method_slot_projection),
                );
                let disposition = match (refused, disposition) {
                    (Some(text), _) => SlotDisposition::PhysicalBaseline(text),
                    (None, SlotDisposition::PhysicalBaseline(text)) if !origins.is_empty() => {
                        SlotDisposition::ProjectedDeclaration(MethodDeclaration {
                            text,
                            derived: origins,
                        })
                    }
                    (None, other) => other,
                };
                (method.item.index, disposition)
            });
    let mut metadata_positions = Vec::new();
    let mut record_body = record_body;
    let written = write_root_class(
        RootClassUnit {
            header: RootClassHeader {
                this_class: &declaration.item.declaration.this_class,
                name: &declaration.name,
                declaration: &declaration.declaration,
                annotation_uses: &declaration.annotation_uses,
                annotation_refusals: &declaration.annotation_refusals,
                generic_signature: declaration
                    .generic_signature
                    .as_ref()
                    .map(|signature| signature.0.as_slice()),
                generic_refusal: declaration.generic_refusal.as_deref(),
            },
            body_markers: context.array_helper_markers.unwrap_or_default(),
            enum_projection,
            member_table,
            declared_methods,
            presented_methods: u64::try_from(methods.len()).unwrap_or(u64::MAX),
            execution,
            member,
            nested_classes,
        },
        header_origins,
        field_slots,
        method_slots,
        |position| {
            metadata_positions.push(position.clone());
            if let Some(callback) = record_body.as_deref_mut() {
                callback(position);
            }
        },
    )?;
    let mut metadata = Vec::with_capacity(1 + metadata_positions.len());
    if written.header_range.start < written.header_range.end {
        metadata.push(crate::ClassSourceMetadataOrigin {
            kind: crate::ClassSourceMetadataKind::ClassHeader,
            start: written.header_range.start,
            end: written.header_range.end,
            anchor: MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: declaration.item.definition.clone(),
            },
        });
    }
    for position in metadata_positions {
        match position {
            crate::class_unit::RootBodyPosition::Field { index, range } => {
                if let Some(field) = fields.iter().find(|field| field.item.index == index) {
                    metadata.push(crate::ClassSourceMetadataOrigin {
                        kind: crate::ClassSourceMetadataKind::FieldDeclaration,
                        start: range.start,
                        end: range.end,
                        anchor: MemberFamilyPhysicalAnchor::Field {
                            field: field.item.identity.clone(),
                            index,
                        },
                    });
                }
            }
            crate::class_unit::RootBodyPosition::Method { index, range } => {
                if let Some(method) = methods.iter().find(|method| method.item.index == index) {
                    metadata.push(crate::ClassSourceMetadataOrigin {
                        kind: crate::ClassSourceMetadataKind::MethodDeclaration,
                        start: range.start,
                        end: range.end,
                        anchor: MemberFamilyPhysicalAnchor::MethodSignature {
                            method: method.item.identity.clone(),
                        },
                    });
                }
            }
            crate::class_unit::RootBodyPosition::BeforeMethods(_) => {}
        }
    }
    let map = ClassSourceMap::bind_full(
        &written.text,
        crate::ClassSourceMapState::NotRequested,
        written.map.records().to_vec(),
        metadata,
        Vec::new(),
    )?;
    Some(WrittenRoot { map, ..written })
}

/// Local spans of one recovered method's own source segments, inside `method.text`.
///
/// A segment whose primary anchor names no method is omitted. So is one
/// [`ClassSourceMethod::projected_body_span`] cannot place, and one whose placed range is not
/// the slice of method text the writer copies. A newline segment matches that slice against
/// [`placed_slice_expected`]: a line-start segment after the region's indent, a mid-line
/// segment with that indent only on the lines after the first. Both the primary anchor and all
/// derived physical anchors (such as an inlined accessor or synthetic bridge body at the same or
/// different BCI) are preserved in anchor order without merging distinct physical owners.
fn recovered_body_origins(method: &ClassSourceMethod) -> Vec<MemberFamilyDerivedProjection> {
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        return Vec::new();
    };
    let Some(span_index) = crate::class_unit::channels::source_proof::ProjectedBodySpanIndex::new(
        method.declaration.as_deref(),
        Some(report.as_ref()),
        &method.markers,
        &method.item.name,
        &method.item.descriptor,
        &method.annotations,
        &report.text,
        None,
        &[],
    ) else {
        return Vec::new();
    };
    let mut derived = Vec::new();
    for segment in report.source_map.segments() {
        let Some(identity) = segment.origin().primary().method() else {
            continue;
        };
        let Some((start, end)) = span_index.map_span(&method.text, segment.start(), segment.end())
        else {
            continue;
        };
        let mut anchors = vec![MemberFamilyPhysicalAnchor::MethodPoint {
            method: identity.clone(),
            bci: segment.origin().primary().bci(),
        }];
        for extra in segment.origin().derived() {
            let Some(extra_method) = extra.method() else {
                continue;
            };
            let candidate = MemberFamilyPhysicalAnchor::MethodPoint {
                method: extra_method.clone(),
                bci: extra.bci(),
            };
            if !anchors.contains(&candidate) {
                anchors.push(candidate);
            }
        }
        derived.push(MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MethodBodyOrigin,
            start,
            end,
            anchors,
        });
    }
    derived
}

fn method_slot_projection(
    method: &MemberFamilyMethodText,
) -> (u64, crate::class_unit::model::MethodDeclaration<'_>) {
    (
        method.index,
        crate::class_unit::model::MethodDeclaration {
            text: &method.text,
            derived: &method.derived,
        },
    )
}

/// The synthetic members one proved non-static child elides inside a fold's nested declaration:
/// the capture field's row and the constructor's synthetic first parameter. The write statement
/// itself is removed from the staged constructor text before this renderer sees it.
#[derive(Clone, Copy)]
pub struct InstanceMemberElision {
    pub capture_field_index: u64,
}

/// The first pass's own class-text projection channels a nested child block carries beside its
/// staged texts: the members its projection omitted, its marker lines, and the member texts its
/// projection substituted. The enum-constant and initializer projections are deliberately absent
/// — a child whose first pass staged either is refused at the fold's child gate rather than
/// degraded here.
pub struct NestedRetainedTexts<'a> {
    pub omitted_methods: &'a [u64],
    pub markers: &'a [String],
    pub member_texts: &'a [ClassSourceProjectedMemberText],
    pub hidden_fields: &'a [u64],
}

/// The caller's row buffer for one folded member. The vecs own no text; they borrow the child and
/// the staged texts for the one `write_root_class` call that spells them.
pub struct PreparedFoldedMember<'a> {
    simple_name: &'a str,
    access_flags: u16,
    non_sealed: bool,
    header_facts: NarrowMemberHeaderFacts<'a>,
    generic_type_parameters: Option<&'a str>,
    old_name: &'a str,
    annotation_uses: &'a [String],
    annotation_refusals: &'a [String],
    child: &'a PhysicalDefinitionId,
    root: &'a PhysicalDefinitionId,
    fields: Vec<NarrowMemberField<'a>>,
    field_texts: Vec<FoldedMemberProjectedField<'a>>,
    methods: Vec<NarrowMemberMethod<'a>>,
    method_texts: Vec<NarrowMemberStagedMethod<'a>>,
    fold_targets: &'a [(&'a str, &'a str)],
    capture_field_index: Option<u64>,
    omitted_methods: &'a [u64],
    retained_markers: &'a [String],
    retained_member_texts: &'a [ClassSourceProjectedMemberText],
    hidden_fields: &'a [u64],
    folded_record: Option<&'a crate::class_unit::FoldedRecordUnit>,
}

/// Borrowed rows and metadata for preparing a folded nested member unit.
pub struct PreparedFoldedMemberInput<'a> {
    pub simple_name: &'a str,
    pub access_flags: u16,
    pub non_sealed: bool,
    pub declaration: &'a ClassSourceDeclaration,
    pub generic_type_parameters: Option<&'a str>,
    pub fields: &'a [ClassSourceField],
    pub field_texts: &'a [MemberFamilyMethodText],
    pub methods: &'a [ClassSourceMethod],
    pub method_texts: &'a [MemberFamilyMethodText],
    pub fold_targets: &'a [(&'a str, &'a str)],
    pub child_definition: &'a PhysicalDefinitionId,
    pub root_definition: &'a PhysicalDefinitionId,
    pub elision: Option<InstanceMemberElision>,
    pub retained: NestedRetainedTexts<'a>,
    pub folded_record: Option<&'a crate::class_unit::FoldedRecordUnit>,
}

/// Hold one folded child's rows without spelling them. The class-unit writer owns the placement,
/// the re-spelling and the derived ranges, in the same root traversal as the folded siblings.
pub fn prepared_folded_member<'a>(
    input: PreparedFoldedMemberInput<'a>,
) -> PreparedFoldedMember<'a> {
    use crate::class_unit::model::ProjectedFieldDeclaration;

    let PreparedFoldedMemberInput {
        simple_name,
        access_flags,
        non_sealed,
        declaration,
        generic_type_parameters,
        fields,
        field_texts,
        methods,
        method_texts,
        fold_targets,
        child_definition,
        root_definition,
        elision,
        retained,
        folded_record,
    } = input;

    let facts = &declaration.item.declaration;
    PreparedFoldedMember {
        simple_name,
        access_flags,
        non_sealed,
        header_facts: NarrowMemberHeaderFacts {
            this_class: &facts.this_class,
            flags: facts.access_flags,
            super_class: facts.super_class.as_ref(),
            interfaces: &facts.interfaces,
        },
        generic_type_parameters,
        old_name: &declaration.name,
        annotation_uses: &declaration.annotation_uses,
        annotation_refusals: &declaration.annotation_refusals,
        child: child_definition,
        root: root_definition,
        fields: fields
            .iter()
            .map(|field| NarrowMemberField {
                index: field.item.index,
                identity: &field.item.identity,
                annotations: field.annotations.uses.as_slice(),
                declaration: field.declaration.as_deref(),
                markers: field.markers.as_slice(),
            })
            .collect(),
        field_texts: field_texts
            .iter()
            .map(|text| FoldedMemberProjectedField {
                index: text.index,
                declaration: ProjectedFieldDeclaration {
                    text: &text.text,
                    derived: &text.derived,
                },
            })
            .collect(),
        methods: methods
            .iter()
            .map(|method| NarrowMemberMethod {
                index: method.item.index,
                identity: &method.item.identity,
                text: method.text.as_str(),
            })
            .collect(),
        method_texts: method_texts
            .iter()
            .map(|method| {
                let (index, declaration) = method_slot_projection(method);
                NarrowMemberStagedMethod { index, declaration }
            })
            .collect(),
        fold_targets,
        capture_field_index: elision.map(|elision| elision.capture_field_index),
        omitted_methods: retained.omitted_methods,
        retained_markers: retained.markers,
        retained_member_texts: retained.member_texts,
        hidden_fields: retained.hidden_fields,
        folded_record,
    }
}

impl<'a> PreparedFoldedMember<'a> {
    pub fn unit(&self) -> FoldedMemberUnit<'_> {
        FoldedMemberUnit {
            simple_name: self.simple_name,
            access_flags: self.access_flags,
            non_sealed: self.non_sealed,
            header_facts: self.header_facts,
            generic_type_parameters: self.generic_type_parameters,
            old_name: self.old_name,
            annotation_uses: self.annotation_uses,
            annotation_refusals: self.annotation_refusals,
            child: self.child,
            root: self.root,
            fields: &self.fields,
            field_texts: &self.field_texts,
            methods: &self.methods,
            method_texts: &self.method_texts,
            fold_targets: self.fold_targets,
            capture_field_index: self.capture_field_index,
            omitted_methods: self.omitted_methods,
            retained_markers: self.retained_markers,
            retained_member_texts: self.retained_member_texts,
            hidden_fields: self.hidden_fields,
            folded_record: self.folded_record,
        }
    }
}

/// The caller's row buffer for one nested enum. The vecs own no physical text; they borrow the
/// child and the staged method texts for the one write that spells this enum and its descendants.
pub struct PreparedNestedEnumMember<'a> {
    simple_name: &'a str,
    access_flags: u16,
    header_facts: NarrowMemberHeaderFacts<'a>,
    projection: ClassSourceEnumProjectionTexts,
    fields: Vec<NestedEnumField<'a>>,
    methods: Vec<NestedEnumMethod<'a>>,
    method_texts: Vec<MemberFamilyMethodText>,
    descendant: Option<Box<PreparedNestedEnumMember<'a>>>,
    anchors: Vec<MemberFamilyPhysicalAnchor>,
}

impl PreparedNestedEnumMember<'_> {
    fn with_unit<R>(
        &self,
        descendant: Option<&NestedEnumUnit<'_>>,
        finish: impl FnOnce(&NestedEnumUnit<'_>) -> R,
    ) -> R {
        let staged = self
            .method_texts
            .iter()
            .map(|method| NestedEnumStagedMethod {
                index: method.index,
                declaration: MethodDeclaration {
                    text: method.text.as_str(),
                    derived: method.derived.as_slice(),
                },
            })
            .collect::<Vec<_>>();
        let unit = NestedEnumUnit {
            simple_name: self.simple_name,
            access_flags: self.access_flags,
            header_facts: self.header_facts,
            projection: &self.projection,
            fields: &self.fields,
            methods: &self.methods,
            staged_methods: &staged,
            descendant,
            anchors: &self.anchors,
        };
        finish(&unit)
    }
}

/// Borrowed rows and projection texts for preparing a nested enum member unit.
pub struct PreparedNestedEnumMemberInput<'a> {
    pub simple_name: &'a str,
    pub access_flags: u16,
    pub declaration: &'a ClassSourceDeclaration,
    pub fields: &'a [ClassSourceField],
    pub methods: &'a [ClassSourceMethod],
    pub projection: ClassSourceEnumProjectionTexts,
    pub method_texts: Vec<MemberFamilyMethodText>,
    pub descendant: Option<Box<PreparedNestedEnumMember<'a>>>,
    pub anchors: Vec<MemberFamilyPhysicalAnchor>,
}

/// Hold one proved enum's rows without spelling them. The class-unit writer owns the placement,
/// the descendant chain and the derived ranges.
pub fn prepared_nested_enum_member<'a>(
    input: PreparedNestedEnumMemberInput<'a>,
) -> PreparedNestedEnumMember<'a> {
    let PreparedNestedEnumMemberInput {
        simple_name,
        access_flags,
        declaration,
        fields,
        methods,
        projection,
        method_texts,
        descendant,
        anchors,
    } = input;
    let facts = &declaration.item.declaration;
    PreparedNestedEnumMember {
        simple_name,
        access_flags,
        header_facts: NarrowMemberHeaderFacts {
            this_class: &facts.this_class,
            flags: facts.access_flags,
            super_class: facts.super_class.as_ref(),
            interfaces: &facts.interfaces,
        },
        projection,
        fields: fields
            .iter()
            .map(|field| NestedEnumField {
                index: field.item.index,
                annotations: field.annotations.uses.as_slice(),
                declaration: PhysicalFieldDeclaration {
                    declaration: field.declaration.as_deref(),
                    markers: field.markers.as_slice(),
                },
            })
            .collect(),
        methods: methods
            .iter()
            .map(|method| NestedEnumMethod {
                index: method.item.index,
                identity: &method.item.identity,
                text: method.text.as_str(),
            })
            .collect(),
        method_texts,
        descendant,
        anchors,
    }
}

/// Lend the enum chain and spell it once. Any level that returns nothing drops the chain.
fn render_nested_enum_member(
    member: &PreparedNestedEnumMember<'_>,
) -> Option<NestedClassSourceText> {
    fn rec(
        member: &PreparedNestedEnumMember<'_>,
        done: &mut dyn FnMut(&NestedEnumUnit<'_>) -> Option<NestedClassSourceText>,
    ) -> Option<NestedClassSourceText> {
        if let Some(descendant) = &member.descendant {
            rec(descendant, &mut |child| {
                member.with_unit(Some(child), |unit| done(unit))
            })
        } else {
            member.with_unit(None, |unit| done(unit))
        }
    }
    rec(member, &mut |unit| {
        crate::class_unit::write_nested_enum(unit)
    })
}

#[cfg(test)]
#[path = "tests/source_model_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/same_class_overload_proof_tests.rs"]
mod same_class_overload_proof_tests;

#[cfg(test)]
#[path = "tests/class_map_report_tests.rs"]
mod class_map_report_tests;
