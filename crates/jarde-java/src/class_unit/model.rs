//! Placement of already-proved projections in a class source unit.

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    AttributeShell, CpEntryFacts, CpEntryKind, EnclosingMethodFacts, InnerClassFacts,
    ResolvedInnerClass, attribute_facts, cp_class_name, cp_entry, resolve_inner_classes,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    JvmBytes, JvmString, PhysicalDefinitionId, PhysicalMemberId, PhysicalMethodId,
};
use serde::Serialize;

use crate::source_map::{MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor};
pub use crate::source_proof::{
    ClassSourceEnumSwitchEntry, ClassSourceEnumSwitchProof, MemberCaptureProof, MemberCaptureRead,
};

use std::ops::Range;

/// Resolved `EnclosingMethod` attribute identity for one selected class.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedEnclosingMethod {
    pub class: Vec<u8>,
    pub method: Option<(JvmBytes, JvmBytes)>,
}

/// Typed class-level nesting facts supplied to class-source assembly from the selected class read.
///
/// These remain an internal handoff: they are not method IR or part of the serialized class-source
/// report. Assembly proofs consume them without decoding class attributes again.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClassSourceAssemblyContext {
    pub major_version: Option<u16>,
    pub inner_classes: Vec<InnerClassFacts>,
    pub enclosing_method: Option<EnclosingMethodFacts>,
    /// `NestHost` internal class name, when the `NestHost` attribute is present (JVMS §4.7.28).
    pub nest_host: Option<JvmBytes>,
    /// `NestMembers` internal class names, when the `NestMembers` attribute is present (JVMS
    /// §4.7.29). `Some(vec![])` distinguishes an explicit empty `NestMembers` attribute from an
    /// absent one (`None`), preserving JVMS §4.7.28/29 mutual-exclusion checks.
    pub nest_members: Option<Vec<JvmBytes>>,
    pub resolved_inner_classes: Vec<ResolvedInnerClass>,
    pub resolved_enclosing_method: Option<ResolvedEnclosingMethod>,
}

/// Read the nesting facts the selected class contributes to assembly through the reader's typed
/// attribute parser. The caller supplies only the selected class's own nesting shells.
pub fn read_class_source_assembly_context(
    bytes: &[u8],
    shells: &[AttributeShell],
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<ClassSourceAssemblyContext> {
    let has_nest_members = shells
        .iter()
        .any(|shell| shell.name.raw().0 == b"NestMembers");
    let facts = attribute_facts(bytes, shells, pool, budget)?;
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(facts.inner_classes.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::from(facts.enclosing_method.is_some()))
            .saturating_add(u64::from(facts.nest_host.is_some()))
            .saturating_add(u64::try_from(facts.nest_members.len()).unwrap_or(u64::MAX)),
    )?;
    let resolved_inner_classes = resolve_inner_classes(pool, &facts.inner_classes, budget)?;
    let resolved_enclosing_method = facts
        .enclosing_method
        .as_ref()
        .map(|method| {
            let class = cp_class_name(pool, method.class_index)?.0;
            let member = if method.method_index == 0 {
                None
            } else {
                match &cp_entry(pool, method.method_index)?.kind {
                    CpEntryKind::NameAndType {
                        name, descriptor, ..
                    } => Some((name.clone(), descriptor.clone())),
                    _ => {
                        return Err(Error::invalid_input(
                            "classfile_constant_pool_tag_mismatch",
                            "EnclosingMethod method_index does not refer to a NameAndType constant",
                        ));
                    }
                }
            };
            Ok(ResolvedEnclosingMethod {
                class,
                method: member,
            })
        })
        .transpose()?;
    Ok(ClassSourceAssemblyContext {
        major_version: bytes
            .get(6..8)
            .map(|version| u16::from_be_bytes([version[0], version[1]])),
        inner_classes: facts.inner_classes,
        enclosing_method: facts.enclosing_method,
        nest_host: facts.nest_host,
        nest_members: has_nest_members.then_some(facts.nest_members),
        resolved_inner_classes,
        resolved_enclosing_method,
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemberCallProof {
    pub caller: PhysicalMethodId,
    pub allocation_bci: u32,
    pub copy_bci: u32,
    pub qualifier_bci: u32,
    pub null_check_bci: u32,
    pub null_pop_bci: u32,
    pub constructor_bci: u32,
    pub constructor: PhysicalMethodId,
    pub ordinary_argument_bcis: Vec<u32>,
}

/// A physical, linear bridge from a selected Outer to its direct superclass method.
/// This is evidence only; the family writer must separately accept every use before hiding it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OuterSuperBridgeProof {
    pub bridge: PhysicalMethodId,
    pub outer_name: JvmBytes,
    pub invoke_bci: u32,
    pub target_method: PhysicalMethodId,
    pub target_owner: JvmBytes,
    pub target_name: JvmBytes,
    pub target_descriptor: JvmBytes,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OuterSuperCallProof {
    pub caller: PhysicalMethodId,
    pub call_bci: u32,
    pub capture_read_bci: u32,
    pub argument_bcis: Vec<u32>,
    pub bridge: OuterSuperBridgeProof,
}

/// Complete physical use census within the selected input and request-visible scope. It does
/// not by itself prove Java source overload binding; the writer must establish that separately.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OuterSuperBridgeClosureProof {
    pub bridge: OuterSuperBridgeProof,
    pub calls: Vec<OuterSuperCallProof>,
}

pub use crate::emit::source_map::{
    ClassSourceMap, ClassSourceMapGap, ClassSourceMapGapKind, ClassSourceMapState,
    ClassSourceMetadataKind, ClassSourceMetadataOrigin, MaterializedClassSourceMap,
};

/// One complete root class write: the published text, its cursor-recorded header and nested-group
/// ranges, the bound class source map, and the exact UTF-8 byte count written in the single pass.
/// A refused or stopped write returns none of these; the caller never sees a header origin without
/// the body that follows it.
pub struct WrittenRoot {
    pub text: String,
    pub header_range: Range<usize>,
    pub nested_group: Range<usize>,
    pub map: ClassSourceMap,
    pub written_bytes: u64,
}

/// One enum constructor the projection re-spelled, keyed by the member it replaces.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceEnumConstructorText {
    /// The unchanged physical `method_info` table index of the constructor.
    pub member: u64,
    /// The source constructor text, as placed.
    pub text: String,
}

/// One member's projected text, as the first pass placed it into the assembled class text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceProjectedMemberText {
    /// The unchanged physical `method_info` table index of the member this text substitutes.
    pub member: u64,
    /// The composed text: the member's own declaration and markers, the projection's added
    /// marker lines, and the projected body placed inside them.
    pub text: String,
    /// The projected body this text was placed from, with the anchors a later re-spelling of
    /// that body needs. `None` for a projection this report states as text only — a renamed
    /// lambda companion, an array-constructor rewrite — whose body a later channel may keep but
    /// not re-spell, because no anchor table was emitted for it.
    pub emission: Option<ClassSourceProjectedMemberEmission>,
}

/// The re-spellable half of one projected member text: the emitted body and its own anchor table.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceProjectedMemberEmission {
    /// The emitted body artifact: envelope comments, braces, statements — the text a projection
    /// re-emitted from the member's own same-run program with its edits applied.
    pub body: String,
    /// The marker lines the projection added beside the member's own markers.
    pub extra_markers: Vec<String>,
    /// The emitted body's anchor table: byte ranges in `body` with the physical instruction
    /// positions their nodes came from. Only segments anchored to this member are retained; a
    /// spliced-in donor body (an inlined companion) keeps its own member's anchors and is not
    /// re-spellable through this table.
    pub segments: Vec<ClassSourceBodySegment>,
}

/// One anchor of a projected member emission: a byte range and the physical positions it states.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceBodySegment {
    /// Start of the range, in bytes of [`ClassSourceProjectedMemberEmission::body`].
    pub start: u64,
    /// End of the range, in bytes of the same body.
    pub end: u64,
    /// The bytecode indexes of the physical instructions this range's nodes came from.
    pub bcis: Vec<u32>,
}

/// The unit's own enum-constant projection as staged texts: the constants list, the source
/// constructors and the static initializer suffix, with the physical indices they replace or
/// omit. A stopped or refused proof never reaches this retention.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceEnumProjectionTexts {
    /// Physical field indices of the projected enum constants.
    pub constant_field_indices: Vec<u64>,
    /// The backing array field the projection's constants replaced.
    pub backing_field_index: u64,
    /// Physical method indices the projection omits (`values`/`valueOf` and the like).
    pub implicit_method_indices: Vec<u64>,
    /// The constants list text, as placed.
    pub constants_text: String,
    /// The source constructor texts, each with the physical method index it replaces.
    pub constructor_texts: Vec<ClassSourceEnumConstructorText>,
    /// The proved static initializer suffix, when one was staged.
    pub initializer_text: Option<String>,
    /// Anonymous constant-body subclass definitions folded inline into this enum's source.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folded_subclasses: Vec<PhysicalDefinitionId>,
}

/// One nested class's already-prepared source text, with the child-local byte ranges its
/// writer anchored. The root writer shifts those ranges when it appends the text.
pub struct NestedClassSourceText {
    pub text: String,
    pub derived: Vec<MemberFamilyDerivedProjection>,
}

/// Header facts [`crate::emit::writer::render_narrow_member_unit`] spells for one narrow member.
#[derive(Clone, Copy)]
pub struct NarrowMemberHeaderFacts<'a> {
    pub this_class: &'a JvmString,
    pub flags: u16,
    pub super_class: Option<&'a JvmString>,
    pub interfaces: &'a [JvmString],
}

/// The generic-static certificate of one narrow member: the field it re-spells, that field's
/// declaration text, and the bridge method point recorded on the header.
#[derive(Clone, Copy)]
pub struct NarrowMemberGenericStatic<'a> {
    pub field_index: u64,
    pub declaration: &'a str,
    pub bridge: &'a PhysicalMethodId,
    pub invoke_bci: u32,
}

/// One physical field row of a narrow member, in table order.
#[derive(Clone, Copy)]
pub struct NarrowMemberField<'a> {
    pub index: u64,
    pub identity: &'a PhysicalMemberId,
    pub annotations: &'a [String],
    pub declaration: Option<&'a str>,
    pub markers: &'a [String],
}

/// One physical method row of a narrow member, in table order.
#[derive(Clone, Copy)]
pub struct NarrowMemberMethod<'a> {
    pub index: u64,
    pub identity: &'a PhysicalMethodId,
    pub text: &'a str,
}

/// One staged method text a narrow or folded member appends in place of the physical row.
pub struct NarrowMemberStagedMethod<'a> {
    pub index: u64,
    pub declaration: MethodDeclaration<'a>,
}

/// One projected field text a folded member appends in place of the physical row.
#[derive(Clone, Copy)]
pub struct FoldedMemberProjectedField<'a> {
    pub index: u64,
    pub declaration: ProjectedFieldDeclaration<'a>,
}

/// The narrow member one root class owns and renders in the same traversal as its own body.
///
/// These borrows are the arguments of [`crate::emit::writer::render_narrow_member_unit`].
#[derive(Clone, Copy)]
pub struct NarrowMemberUnit<'a> {
    pub simple_name: &'a str,
    pub access_flags: u16,
    pub header_facts: NarrowMemberHeaderFacts<'a>,
    pub old_name: &'a str,
    pub annotation_uses: &'a [String],
    pub child: &'a PhysicalDefinitionId,
    pub root: &'a PhysicalDefinitionId,
    pub capture_field_index: Option<u64>,
    pub generic_static: Option<NarrowMemberGenericStatic<'a>>,
    pub fields: &'a [NarrowMemberField<'a>],
    pub methods: &'a [NarrowMemberMethod<'a>],
    pub hidden_fields: &'a [u64],
    pub omitted_methods: &'a [u64],
    pub staged_methods: &'a [NarrowMemberStagedMethod<'a>],
}

/// One physical field row of a nested enum, in table order.
pub struct NestedEnumField<'a> {
    pub index: u64,
    pub annotations: &'a [String],
    pub declaration: PhysicalFieldDeclaration<'a>,
}

/// One physical method row of a nested enum, in table order.
#[derive(Clone, Copy)]
pub struct NestedEnumMethod<'a> {
    pub index: u64,
    pub identity: &'a PhysicalMethodId,
    pub text: &'a str,
}

/// One staged method text a nested enum appends in place of the physical row.
pub struct NestedEnumStagedMethod<'a> {
    pub index: u64,
    pub declaration: MethodDeclaration<'a>,
}

/// One nested enum, still the rows [`crate::emit::writer::write_nested_enum`] spells.
///
/// `descendant` is the next enum in this chain, not its rendered text. The writer spells that
/// descendant while it spells this enum; a level that cannot be spelled drops the whole chain.
#[derive(Clone, Copy)]
pub struct NestedEnumUnit<'a> {
    pub simple_name: &'a str,
    pub access_flags: u16,
    pub header_facts: NarrowMemberHeaderFacts<'a>,
    pub projection: &'a ClassSourceEnumProjectionTexts,
    pub fields: &'a [NestedEnumField<'a>],
    pub methods: &'a [NestedEnumMethod<'a>],
    pub staged_methods: &'a [NestedEnumStagedMethod<'a>],
    pub descendant: Option<&'a NestedEnumUnit<'a>>,
    pub anchors: &'a [MemberFamilyPhysicalAnchor],
}

/// Projected custom or compact canonical constructor of a folded nested record, carrying the
/// byte range of the emitted statement body and its `SourceMap` anchor segments so `MemberFold`
/// can prove and rewrite sibling type references inside the constructor body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoldedRecordCustomConstructor {
    pub index: u64,
    pub text: String,
    pub body_start: usize,
    pub body_end: usize,
    pub body_segments: Vec<(u64, u64, Vec<u32>)>,
}

/// One proved static nested Java 17+ `record` carried through `ClassRecoveryWorkspace` and
/// [`FoldedMemberUnit`] for inline emission inside its enclosing `class` or `interface`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoldedRecordUnit {
    pub proved: crate::class_unit::channels::record_unit::ProvedRecord,
    /// Projected custom or compact canonical constructor emitted without the leading `super();`,
    /// when `proved.canonical_constructor` is `Custom`.
    pub custom_constructor: Option<FoldedRecordCustomConstructor>,
}

/// One folded nested member, still the rows [`crate::emit::writer::write_root_class`] spells.
///
/// The root writer spells every sibling in one traversal, before it records a root range, and then
/// appends the resulting text as [`RootNestedDeclarations::Siblings`].
#[derive(Clone, Copy)]
pub struct FoldedMemberUnit<'a> {
    pub simple_name: &'a str,
    pub access_flags: u16,
    pub non_sealed: bool,
    pub header_facts: NarrowMemberHeaderFacts<'a>,
    pub generic_type_parameters: Option<&'a str>,
    pub old_name: &'a str,
    pub annotation_uses: &'a [String],
    pub annotation_refusals: &'a [String],
    pub child: &'a PhysicalDefinitionId,
    pub root: &'a PhysicalDefinitionId,
    pub fields: &'a [NarrowMemberField<'a>],
    pub field_texts: &'a [FoldedMemberProjectedField<'a>],
    pub methods: &'a [NarrowMemberMethod<'a>],
    pub method_texts: &'a [NarrowMemberStagedMethod<'a>],
    pub fold_targets: &'a [(&'a str, &'a str)],
    pub capture_field_index: Option<u64>,
    pub omitted_methods: &'a [u64],
    pub retained_markers: &'a [String],
    pub retained_member_texts: &'a [ClassSourceProjectedMemberText],
    pub hidden_fields: &'a [u64],
    pub folded_record: Option<&'a FoldedRecordUnit>,
}

/// One nested annotation, the facts [`crate::emit::writer::write_nested_annotation`] spells.
///
/// Whether the root already placed a body item is not a fact of this annotation. The caller passes
/// that placement in when it appends the spelled block.
#[derive(Clone, Copy)]
pub struct NestedAnnotationUnit<'a> {
    pub simple_name: &'a str,
    pub access_flags: u16,
    pub header_facts: NarrowMemberHeaderFacts<'a>,
    pub method_text: &'a str,
    pub owner: &'a PhysicalDefinitionId,
    pub child: &'a PhysicalDefinitionId,
}

/// The nested children one root class is finished with, and the separator each one follows.
///
/// `Siblings` states children the root places in input order after its own body: each of them
/// follows what precedes it by one newline iff the root placed a body item. `DeclarationPair`
/// states the two children one declaration pair places: the first follows the root's own body the
/// way a sibling does, and the second follows the first by exactly one newline whatever the root's
/// body placed. `FoldedSiblings` states that same sibling placement as rows rather than text;
/// [`crate::emit::writer::write_root_class`] spells them and finishes the text as `Siblings`.
/// Every child keeps its own local table, so the writer rebases one table per appended child
/// instead of one table for the whole run.
pub enum RootNestedDeclarations<'a> {
    Siblings(&'a [NestedClassSourceText]),
    DeclarationPair([NestedClassSourceText; 2]),
    FoldedSiblings(&'a [FoldedMemberUnit<'a>]),
}

pub struct PhysicalFieldDeclaration<'a> {
    pub declaration: Option<&'a str>,
    pub markers: &'a [String],
}

#[derive(Clone, Copy)]
pub struct ProjectedFieldDeclaration<'a> {
    pub text: &'a str,
    pub derived: &'a [MemberFamilyDerivedProjection],
}

pub enum FieldDeclaration<'a> {
    Physical(PhysicalFieldDeclaration<'a>),
    Projected(ProjectedFieldDeclaration<'a>),
}

pub struct HiddenAssertField<'a> {
    pub identity: &'a PhysicalMemberId,
    pub index: u64,
}

/// Placement of a root field, including whether its omission carries a derived record.
pub enum RootFieldDisposition<'a> {
    OmittedByEnum,
    HiddenAssert(HiddenAssertField<'a>),
    Visible {
        annotations: &'a [String],
        declaration: FieldDeclaration<'a>,
    },
}

pub struct EnumFieldProjections<'a> {
    pub constants: &'a [u64],
    pub backing_field: u64,
}

pub struct RootFieldProjections<'a> {
    pub enum_fields: Option<EnumFieldProjections<'a>>,
    pub assert_fields: &'a [u64],
}

impl<'a> RootFieldProjections<'a> {
    pub fn disposition(
        &self,
        (index, identity): (u64, &'a PhysicalMemberId),
        annotations: &'a [String],
        baseline: PhysicalFieldDeclaration<'a>,
        mut field_texts: impl Iterator<Item = (u64, ProjectedFieldDeclaration<'a>)>,
    ) -> RootFieldDisposition<'a> {
        if self.enum_fields.as_ref().is_some_and(|projection| {
            index == projection.backing_field || projection.constants.contains(&index)
        }) {
            return RootFieldDisposition::OmittedByEnum;
        }
        if self.assert_fields.contains(&index) {
            return RootFieldDisposition::HiddenAssert(HiddenAssertField { identity, index });
        }
        let declaration = match field_texts.find(|(row, _)| *row == index) {
            Some((_, projected)) => FieldDeclaration::Projected(projected),
            None => FieldDeclaration::Physical(baseline),
        };
        RootFieldDisposition::Visible {
            annotations,
            declaration,
        }
    }
}

pub struct MethodDeclaration<'a> {
    pub text: &'a str,
    pub derived: &'a [MemberFamilyDerivedProjection],
}

impl<'a> MethodDeclaration<'a> {
    fn plain(text: &'a str) -> Self {
        Self { text, derived: &[] }
    }
}

/// The single placement decision for a physical root method slot.
pub enum SlotDisposition<'a> {
    HiddenByProof,
    ProjectedDeclaration(MethodDeclaration<'a>),
    PhysicalBaseline(&'a str),
}

impl<'a> SlotDisposition<'a> {
    pub fn declaration(self) -> Option<MethodDeclaration<'a>> {
        match self {
            Self::HiddenByProof => None,
            Self::ProjectedDeclaration(declaration) => Some(declaration),
            Self::PhysicalBaseline(text) => Some(MethodDeclaration::plain(text)),
        }
    }
}

pub struct RootMethodProjections<'a> {
    pub enum_methods: Option<&'a ClassSourceEnumProjectionTexts>,
    pub initializer_projected: bool,
    pub omitted_methods: &'a [u64],
    pub member_texts: &'a [ClassSourceProjectedMemberText],
}

impl<'a> RootMethodProjections<'a> {
    /// Resolve placement after the modification plan has admitted the projections.
    pub fn disposition(
        &self,
        (index, identity, baseline): (u64, &PhysicalMethodId, &'a str),
        mut outer_super_bridges: impl Iterator<Item = &'a PhysicalMethodId>,
        mut hidden_access_bridges: impl Iterator<Item = u64>,
        member_family_methods: impl Iterator<Item = (u64, MethodDeclaration<'a>)>,
        local_methods: impl Iterator<Item = (u64, MethodDeclaration<'a>)>,
    ) -> SlotDisposition<'a> {
        if outer_super_bridges.any(|bridge| bridge == identity)
            || hidden_access_bridges.any(|bridge| bridge == index)
            || self.omitted_methods.contains(&index)
        {
            return SlotDisposition::HiddenByProof;
        }
        if let Some(projection) = self.enum_methods {
            if let Some(constructor) = projection
                .constructor_texts
                .iter()
                .find(|constructor| constructor.member == index)
            {
                return SlotDisposition::ProjectedDeclaration(MethodDeclaration::plain(
                    &constructor.text,
                ));
            }
            if projection.implicit_method_indices.contains(&index) {
                return SlotDisposition::HiddenByProof;
            }
        }
        if (self.initializer_projected || self.enum_methods.is_some())
            && identity.name.0 == b"<clinit>"
            && identity.descriptor.0 == b"()V"
        {
            return SlotDisposition::HiddenByProof;
        }
        let first_pass_methods = self
            .member_texts
            .iter()
            .map(|row| (row.member, MethodDeclaration::plain(&row.text)));
        match member_family_methods
            .chain(local_methods)
            .chain(first_pass_methods)
            .find(|(row, _)| *row == index)
        {
            Some((_, declaration)) => SlotDisposition::ProjectedDeclaration(declaration),
            None => SlotDisposition::PhysicalBaseline(baseline),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, MemberKey, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };

    use crate::source_map::{MemberFamilyDerivedKind, MemberFamilyPhysicalAnchor};

    #[test]
    fn root_field_enum_omission_precedes_anchored_assert_hiding() {
        let identity = PhysicalMemberId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("root".into()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("root-digest".into()),
                    length: 7,
                },
                variant: PhysicalVariant::Base,
            },
            member: MemberKey::Field {
                name: JvmBytes(b"field".to_vec()),
                descriptor: JvmBytes(b"Z".to_vec()),
            },
        };
        let projections = RootFieldProjections {
            enum_fields: Some(EnumFieldProjections {
                constants: &[1],
                backing_field: 2,
            }),
            assert_fields: &[1, 2, 3],
        };
        let disposition = |index| {
            projections.disposition(
                (index, &identity),
                &[],
                PhysicalFieldDeclaration {
                    declaration: Some("boolean field"),
                    markers: &[],
                },
                std::iter::once((
                    index,
                    ProjectedFieldDeclaration {
                        text: "boolean projected;",
                        derived: &[],
                    },
                )),
            )
        };
        for index in [1, 2] {
            assert!(matches!(
                disposition(index),
                RootFieldDisposition::OmittedByEnum
            ));
        }
        let RootFieldDisposition::HiddenAssert(hidden) = disposition(3) else {
            panic!("expected the assert projection to hide the field");
        };
        let entry = hidden.record_at(10..30);
        assert_eq!(entry.kind, MemberFamilyDerivedKind::HiddenAssertSwitchField);
        assert_eq!(entry.start..entry.end, 10..30);
        assert_eq!(
            entry.anchors,
            [
                MemberFamilyPhysicalAnchor::Field {
                    field: identity.clone(),
                    index: 3,
                },
                MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: identity.owner.clone(),
                },
            ]
        );
    }
}
