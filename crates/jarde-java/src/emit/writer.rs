//! Root class envelope writing, class member chunk writing and placement of chunk-local
//! provenance.

use std::ops::Range;

use jarde_reader::artifact::budget_dimension_code;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{MemberTablePhase, MemberTableStop};
use jarde_reader::error::Error as ReaderError;
use jarde_reader::model::{ExecutionReport, JvmString, PhysicalDefinitionId, TerminationReason};

use crate::class_unit::channels::record_unit::{
    ProvedRecord, RecordCanonicalConstructor, RecordNesting,
};
use crate::class_unit::model::{
    ClassSourceEnumProjectionTexts, ClassSourceMap, FieldDeclaration, FoldedMemberUnit,
    HiddenAssertField, MethodDeclaration, NarrowMemberUnit, NestedAnnotationUnit,
    NestedClassSourceText, NestedEnumUnit, PhysicalFieldDeclaration, ProjectedFieldDeclaration,
    RootFieldDisposition, RootNestedDeclarations, SlotDisposition, WrittenRoot,
};
use crate::facts::{ACC_PRIVATE, ACC_PUBLIC, ACC_STATIC};
use crate::names::class_package_name;
use crate::source_map::{
    MemberFamilyDerivedKind, MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor,
};
use crate::source_proof::{comment_member, comment_name, declaration_member, indent};

const ACC_PROTECTED: u16 = 0x0004;
const ACC_FINAL: u16 = 0x0010;
const ACC_ABSTRACT: u16 = 0x0400;
const ACC_STRICT: u16 = 0x0800;
const SOURCE_NESTED_ENUM_FLAGS: u16 =
    ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED | ACC_ABSTRACT | ACC_FINAL | ACC_STRICT;
const SOURCE_NESTED_CLASS_FLAGS: u16 = SOURCE_NESTED_ENUM_FLAGS | ACC_STATIC;

impl HiddenAssertField<'_> {
    pub fn record_at(self, range: Range<usize>) -> MemberFamilyDerivedProjection {
        MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::HiddenAssertSwitchField,
            start: range.start,
            end: range.end,
            anchors: vec![
                MemberFamilyPhysicalAnchor::Field {
                    field: self.identity.clone(),
                    index: self.index,
                },
                MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: self.identity.owner.clone(),
                },
            ],
        }
    }
}

/// Why a budgeted single-pass root class write stopped without publishing text or source map.
#[derive(Debug)]
pub enum ClassWriteError {
    /// A unit header or chunk-local UTF-8 byte range could not be spelled or bound.
    InvalidUnit,
    /// The shared run budget (`OutputBytes`, `ElapsedMillis`, or `Cancelled`) refused a write.
    Stopped(ReaderError),
}

/// Single-pass UTF-8 writer cursor that synchronously records byte positions and charges
/// `CountedBudgetDimension::OutputBytes` on every emitted slice when a `Budget` is attached.
struct ClassEmitter<'b> {
    out: String,
    budget: Option<&'b mut Budget>,
    written_bytes: u64,
}

impl<'b> ClassEmitter<'b> {
    fn new(budget: Option<&'b mut Budget>) -> Self {
        Self {
            out: String::new(),
            budget,
            written_bytes: 0,
        }
    }

    fn pos(&self) -> usize {
        self.out.len()
    }

    fn written_bytes(&self) -> u64 {
        self.written_bytes
    }

    fn put_str(&mut self, s: &str) -> Result<(), ClassWriteError> {
        if let Some(budget) = self.budget.as_deref_mut() {
            budget.poll().map_err(ClassWriteError::Stopped)?;
            if !s.is_empty() {
                budget
                    .charge(
                        CountedBudgetDimension::OutputBytes,
                        u64::try_from(s.len()).unwrap_or(u64::MAX),
                    )
                    .map_err(ClassWriteError::Stopped)?;
            }
        }
        self.out.push_str(s);
        self.written_bytes = self
            .written_bytes
            .saturating_add(u64::try_from(s.len()).unwrap_or(u64::MAX));
        Ok(())
    }

    fn put_char(&mut self, ch: char) -> Result<(), ClassWriteError> {
        let mut buf = [0u8; 4];
        self.put_str(ch.encode_utf8(&mut buf))
    }

    fn into_string(self) -> String {
        debug_assert_eq!(self.written_bytes, self.out.len() as u64);
        self.out
    }
}

impl ProjectedFieldDeclaration<'_> {
    /// Append a flat root field, preserving refusal for invalid local UTF-8 ranges.
    pub fn append_to(
        self,
        out: &mut String,
        derived: &mut Vec<MemberFamilyDerivedProjection>,
    ) -> Option<()> {
        for entry in self.derived {
            self.text.get(entry.start..entry.end)?;
        }
        append_flat_declaration(out, self.text, self.derived, derived)
    }

    fn emit_to(
        self,
        emitter: &mut ClassEmitter<'_>,
        derived: &mut Vec<MemberFamilyDerivedProjection>,
    ) -> Result<(), ClassWriteError> {
        for entry in self.derived {
            if self.text.get(entry.start..entry.end).is_none() {
                return Err(ClassWriteError::InvalidUnit);
            }
        }
        emit_flat_declaration(emitter, self.text, self.derived, derived)
    }
}

/// The already-selected header facts of one root class, handed over by the façade for Java to
/// spell: the class file's own `this_class`, the selected source name and declaration text, and
/// the class-level annotation and `Signature` outcomes. Java owns the source text; the façade
/// owns the selection that produced these values.
pub struct RootClassHeader<'a> {
    pub this_class: &'a JvmString,
    pub name: &'a str,
    pub declaration: &'a str,
    pub annotation_uses: &'a [String],
    pub annotation_refusals: &'a [String],
    pub generic_signature: Option<&'a [u8]>,
    pub generic_refusal: Option<&'a str>,
}

/// Append one root class's envelope: the presentation comment, the `package` line the class's
/// own name states, the class-level annotation uses and refusals, the class `Signature` line,
/// then the declaration and its opening brace.
///
/// The `package` statement is the one thing written above the class: a name with no `/` states
/// none — the default package, which source spells with no statement at all. An annotation
/// refusal is written exactly as the caller spelled it; the `Signature` and its refusal go
/// through [`crate::comment_text`], because Java reads `\uXXXX` before it lexes. A nested name's
/// `Signature` is described as projected through the nested member proof, a top-level one through
/// the physical parent erasure proof alone.
///
/// Returns the cursor range of the declaration through the opening brace, excluding the final
/// newline: the range the caller binds its own bridge origins against.
fn emit_root_header(
    emitter: &mut ClassEmitter<'_>,
    header: RootClassHeader<'_>,
) -> Result<Range<usize>, ClassWriteError> {
    emitter.put_str(&format!(
        "// jarde: presentation of `{}` from the class file's own declaration and one recovery run per member.\n",
        comment_name(header.this_class)
    ))?;
    emitter.put_str(
        "// jarde: not a compilable project: no imports and no resources are claimed (the `package` \
         line is the class file's own name, not a claim about a directory); every place this text is \
         not a full recovery carries a marker of this prefix.\n",
    )?;
    if let Some(package) = class_package_name(&header.this_class.raw().0) {
        emitter.put_str(&format!("package {package};\n\n"))?;
    }
    for use_line in header.annotation_uses {
        emitter.put_str(use_line)?;
        emitter.put_char('\n')?;
    }
    for refusal in header.annotation_refusals {
        emitter.put_str("// jarde: class annotation refused: ")?;
        emitter.put_str(refusal)?;
        emitter.put_char('\n')?;
    }
    if !header.annotation_uses.is_empty() || !header.annotation_refusals.is_empty() {
        emitter.put_char('\n')?;
    }
    if let Some(signature) = header.generic_signature {
        emitter.put_str(&format!(
            "// jarde: class Signature `{}` {}\n",
            crate::comment_text(&String::from_utf8_lossy(signature)),
            if header.generic_refusal.is_some() {
                "not projected"
            } else if header.name.contains('$') {
                "projected after physical parent erasure and nested member proof"
            } else {
                "projected after physical parent erasure proof"
            },
        ))?;
    }
    if let Some(refusal) = header.generic_refusal {
        emitter.put_str("// jarde: class Signature projection refused: ")?;
        emitter.put_str(&crate::comment_text(refusal))?;
        emitter.put_char('\n')?;
    }
    let start = emitter.pos();
    emitter.put_str(header.declaration)?;
    emitter.put_str(" {\n")?;
    Ok(start..emitter.pos() - 1)
}

/// A cursor position of the root class body that the caller binds physical origins against.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RootBodyPosition {
    /// One visible field: its physical field table index, and the range from its first
    /// annotation through the end of its declaration's newline, separators excluded.
    Field { index: u64, range: Range<usize> },
    /// One visible method: its physical method table index and the range of its text.
    Method { index: u64, range: Range<usize> },
    /// The cursor after every field and the enum static initializer, before any method
    /// separator is written — stated once whether or not a method follows.
    BeforeMethods(usize),
}

/// Append the root class body members in order: the projected enum constants, the fields,
/// the enum static initializer suffix and the methods, separating consecutive items by one
/// blank line. A hidden assert field only records its derived range at the current cursor.
///
/// Each field and method slot arrives with its own physical table index, because the written
/// text no longer states that index. `record` receives each visible field after it is written,
/// then [`RootBodyPosition::BeforeMethods`], then each visible method after it is written.
/// Hidden slots emit no member event.
///
/// Returns whether any item was written: `None` refuses an invalid projected local range.
fn emit_root_body<'a>(
    emitter: &mut ClassEmitter<'_>,
    header_start: usize,
    enum_projection: Option<&ClassSourceEnumProjectionTexts>,
    fields: impl Iterator<Item = (u64, RootFieldDisposition<'a>)>,
    methods: impl Iterator<Item = (u64, SlotDisposition<'a>)>,
    derived: &mut Vec<MemberFamilyDerivedProjection>,
    mut record: impl FnMut(RootBodyPosition),
) -> Result<bool, ClassWriteError> {
    let mut first = true;
    if let Some(projection) = enum_projection {
        emitter.put_str(&projection.constants_text)?;
        first = false;
    }
    for (index, disposition) in fields {
        let (annotations, declaration) = match disposition {
            RootFieldDisposition::OmittedByEnum => continue,
            RootFieldDisposition::HiddenAssert(hidden) => {
                // Preserve the interval ending one byte before this slot's write cursor.
                derived.push(hidden.record_at(header_start..emitter.pos() - 1));
                continue;
            }
            RootFieldDisposition::Visible {
                annotations,
                declaration,
            } => (annotations, declaration),
        };
        if !first {
            emitter.put_char('\n')?;
        }
        first = false;
        let start = emitter.pos();
        for annotation in annotations {
            emitter.put_str(&indent(&format!("{annotation}\n"), 1))?;
        }
        match declaration {
            FieldDeclaration::Projected(projected) => projected.emit_to(emitter, derived)?,
            FieldDeclaration::Physical(PhysicalFieldDeclaration {
                declaration: Some(declaration),
                markers,
            }) => emitter.put_str(&declaration_member(declaration, markers))?,
            FieldDeclaration::Physical(PhysicalFieldDeclaration {
                declaration: None,
                markers,
            }) => emitter.put_str(&comment_member(markers))?,
        }
        record(RootBodyPosition::Field {
            index,
            range: start..emitter.pos(),
        });
    }
    if let Some(initializer_text) =
        enum_projection.and_then(|projection| projection.initializer_text.as_deref())
    {
        if !first {
            emitter.put_char('\n')?;
        }
        first = false;
        emitter.put_str(initializer_text)?;
    }
    record(RootBodyPosition::BeforeMethods(emitter.pos()));
    for (index, disposition) in methods {
        let Some(declaration) = disposition.declaration() else {
            continue;
        };
        if !first {
            emitter.put_char('\n')?;
        }
        first = false;
        let start = emitter.pos();
        emit_root_method(emitter, declaration, derived)?;
        record(RootBodyPosition::Method {
            index,
            range: start..emitter.pos(),
        });
    }
    Ok(!first)
}

/// The stable code of one execution plane's stop, or `None` when the plane is `Complete`.
///
/// Shared by every stop marker of a root class source: the façade reads the request's own plane,
/// and the class/source writer reads the member table's stop, which carries the same code shape.
pub fn source_stop_code(execution: &ExecutionReport) -> Option<String> {
    match execution {
        ExecutionReport::Complete { .. } => None,
        ExecutionReport::Partial { reason, .. } | ExecutionReport::Failed { reason, .. } => {
            Some(match reason {
                TerminationReason::BudgetExceeded { dimension } => {
                    format!("budget_exceeded_{}", budget_dimension_code(*dimension))
                }
                TerminationReason::Error { code } | TerminationReason::Unsupported { code } => {
                    code.clone()
                }
            })
        }
        ExecutionReport::Cancelled { .. } => Some("cancelled".to_owned()),
    }
}

/// Append the root class's nested children and its closing brace to `out`.
///
/// `member` is appended first when present, then the children of `nested_classes` in input order;
/// the member's own separators follow the same rule as a sibling's.
/// One blank line separates every child from what precedes it iff the root's own body placed at
/// least one item; the children do not change that fact and the stop marker does not affect it.
/// A declaration pair states its own separators: its first child follows the root's body the way a
/// sibling does, and its second follows the first by exactly one newline. Each child's local
/// ranges are shifted by the byte offset at which its text is appended.
/// The returned range covers every declaration this call appends: `member` when present and the
/// whole `nested_classes` group, separators and trailing newlines included, up to but excluding
/// the closing brace. With neither a member nor any child text it is empty.
/// Already-rendered nested declarations ready for [`finish_root_class`]. Separating this from
/// [`RootNestedDeclarations`] eliminates unspelled `FoldedSiblings` at the type level.
enum RenderedNestedDeclarations<'a> {
    Siblings(&'a [NestedClassSourceText]),
    DeclarationPair([NestedClassSourceText; 2]),
}

fn emit_nested_class<I>(
    emitter: &mut ClassEmitter<'_>,
    has_body_item: bool,
    text: &str,
    local_derived: I,
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) -> Result<(), ClassWriteError>
where
    I: IntoIterator<Item = MemberFamilyDerivedProjection>,
{
    if has_body_item {
        emitter.put_char('\n')?;
    }
    let offset = emitter.pos();
    emitter.put_str(text)?;
    derived.extend(local_derived.into_iter().map(|mut entry| {
        entry.start += offset;
        entry.end += offset;
        entry
    }));
    Ok(())
}

fn emit_finish_root_class(
    emitter: &mut ClassEmitter<'_>,
    has_body_item: bool,
    member: Option<NestedClassSourceText>,
    nested_classes: RenderedNestedDeclarations<'_>,
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) -> Result<Range<usize>, ClassWriteError> {
    let group_start = emitter.pos();
    if let Some(child) = member {
        emit_nested_class(emitter, has_body_item, &child.text, child.derived, derived)?;
    }
    match nested_classes {
        RenderedNestedDeclarations::Siblings(siblings) => {
            for nested in siblings {
                emit_nested_class(
                    emitter,
                    has_body_item,
                    &nested.text,
                    nested.derived.iter().cloned(),
                    derived,
                )?;
            }
        }
        RenderedNestedDeclarations::DeclarationPair([first, second]) => {
            emit_nested_class(emitter, has_body_item, &first.text, first.derived, derived)?;
            emit_nested_class(emitter, true, &second.text, second.derived, derived)?;
        }
    }
    let group = group_start..emitter.pos();
    emitter.put_str("}\n")?;
    Ok(group)
}

/// One root class's already-selected facts, handed over by the façade for Java to render.
///
/// Java owns the complete traversal; the façade supplies the rows and the source-target decision.
/// The narrow member (`member`) is rendered in this traversal, before any root derived record or
/// body position, and appended after the body, ahead of `nested_classes`.
pub struct RootClassUnit<'a> {
    pub header: RootClassHeader<'a>,
    pub body_markers: &'a [String],
    pub enum_projection: Option<&'a ClassSourceEnumProjectionTexts>,
    pub member_table: Option<&'a MemberTableStop>,
    pub declared_methods: u64,
    pub presented_methods: u64,
    pub execution: &'a ExecutionReport,
    pub member: Option<NarrowMemberUnit<'a>>,
    pub nested_classes: RootNestedDeclarations<'a>,
}

/// Render one complete root class source text from the unit's facts.
///
/// The traversal is the single owner of root order: the narrow member when present, then every
/// folded sibling when `nested_classes` is [`RootNestedDeclarations::FoldedSiblings`], then the
/// header, then each header origin (already ordered outer-super bridge before access bridge,
/// carrying only its kind and anchors — Java binds each to the header's declaration range), then
/// the indented body markers, the body members, the stop marker, and finally the rendered member,
/// the nested children and the closing brace. A narrow member or folded sibling that cannot be
/// spelled returns `None` before `record` is touched and before any origin is published.
/// Body positions are collected while the body is written and handed to `record` only after the
/// nested group and closing brace are in place and the derived ranges bind to that text, in the
/// order [`append_root_body`] states. The returned value carries the text, the nested-group range
/// and the map those ranges bound — header origins included. An invalid projected local range, or
/// a range that does not bind to the finished text, returns `None`: `record` is not called and
/// none of those records are published.
pub fn write_root_class<'a>(
    unit: RootClassUnit<'a>,
    header_origins: impl Iterator<Item = (MemberFamilyDerivedKind, Vec<MemberFamilyPhysicalAnchor>)>,
    fields: impl Iterator<Item = (u64, RootFieldDisposition<'a>)>,
    methods: impl Iterator<Item = (u64, SlotDisposition<'a>)>,
    record: impl FnMut(RootBodyPosition),
) -> Option<WrittenRoot> {
    write_root_class_inner(unit, header_origins, fields, methods, None, record).ok()
}

/// Single-pass budgeted variant of [`write_root_class`]: checks `budget.poll()` and charges
/// `CountedBudgetDimension::OutputBytes` synchronously on every UTF-8 slice written through
/// [`ClassEmitter`]. Any stop or invalid span discards the buffer completely without invoking
/// `record` or publishing partial text or source-map entries.
pub fn write_root_class_budgeted<'a, 'b>(
    unit: RootClassUnit<'a>,
    header_origins: impl Iterator<Item = (MemberFamilyDerivedKind, Vec<MemberFamilyPhysicalAnchor>)>,
    fields: impl Iterator<Item = (u64, RootFieldDisposition<'b>)>,
    methods: impl Iterator<Item = (u64, SlotDisposition<'b>)>,
    budget: &mut Budget,
    record: impl FnMut(RootBodyPosition),
) -> Result<WrittenRoot, ClassWriteError> {
    write_root_class_inner(unit, header_origins, fields, methods, Some(budget), record)
}

/// Write one proved record as the source unit javac regenerates it from.
///
/// The declaration is built here from the proof: the proved simple name and the components in
/// record order, each `{name} {type}`. The body is empty because javac derives the canonical
/// constructor, the accessors and the three object methods from the header, so the writer never
/// walks the physical members and never reads a record kind out of text. `header` supplies the
/// same envelope facts as an ordinary class (presentation comments, the `package` line the
/// internal name states, annotation uses and the `Signature` note); its physical `declaration`
/// text is not written. Admission (target, restricted names, the proof itself) is the caller's.
/// The write is the single-pass budgeted root write: a stop returns `Stopped` and publishes
/// no text, map or range.
pub fn write_proved_record(
    header: RootClassHeader<'_>,
    proved: &ProvedRecord,
    execution: &ExecutionReport,
    budget: &mut Budget,
) -> Result<WrittenRoot, ClassWriteError> {
    write_proved_record_with_members(
        header,
        proved,
        std::iter::empty(),
        std::iter::empty(),
        0,
        0,
        execution,
        budget,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn write_proved_record_with_members<'a>(
    header: RootClassHeader<'_>,
    proved: &ProvedRecord,
    fields: impl Iterator<Item = (u64, RootFieldDisposition<'a>)>,
    methods: impl Iterator<Item = (u64, SlotDisposition<'a>)>,
    declared_methods: u64,
    presented_methods: u64,
    execution: &ExecutionReport,
    budget: &mut Budget,
) -> Result<WrittenRoot, ClassWriteError> {
    let visibility = if proved.access_flags & crate::facts::ACC_PUBLIC != 0 {
        "public "
    } else {
        ""
    };
    let mut declaration = format!("{visibility}record {}(", proved.simple_name);
    for (position, component) in proved.components.iter().enumerate() {
        if position > 0 {
            declaration.push_str(", ");
        }
        declaration.push_str(component.ty.spell());
        declaration.push(' ');
        declaration.push_str(&component.name);
    }
    declaration.push(')');
    if !proved.interfaces.is_empty() {
        declaration.push_str(" implements ");
        declaration.push_str(&proved.interfaces.join(", "));
    }
    write_root_class_budgeted(
        RootClassUnit {
            header: RootClassHeader {
                declaration: &declaration,
                name: &proved.simple_name,
                ..header
            },
            body_markers: &[],
            enum_projection: None,
            member_table: None,
            declared_methods,
            presented_methods,
            execution,
            member: None,
            nested_classes: RootNestedDeclarations::Siblings(&[]),
        },
        std::iter::empty(),
        fields,
        methods,
        budget,
        |_| {},
    )
}

fn write_root_class_inner<'a, 'b>(
    unit: RootClassUnit<'a>,
    header_origins: impl Iterator<Item = (MemberFamilyDerivedKind, Vec<MemberFamilyPhysicalAnchor>)>,
    fields: impl Iterator<Item = (u64, RootFieldDisposition<'b>)>,
    methods: impl Iterator<Item = (u64, SlotDisposition<'b>)>,
    budget: Option<&mut Budget>,
    mut record: impl FnMut(RootBodyPosition),
) -> Result<WrittenRoot, ClassWriteError> {
    let RootClassUnit {
        header,
        body_markers,
        enum_projection,
        member_table,
        declared_methods,
        presented_methods,
        execution,
        member,
        nested_classes,
    } = unit;
    let member = match member {
        Some(member) => {
            Some(render_narrow_member_unit(member).ok_or(ClassWriteError::InvalidUnit)?)
        }
        None => None,
    };
    // Spell every folded sibling before the header origins, body and stop marker touch `derived`
    // or `record`. One refusal drops the local text and publishes nothing. The spelled text then
    // takes the sibling path `finish_root_class` already owns.
    let mut rendered_folded = Vec::new();
    if let RootNestedDeclarations::FoldedSiblings(folded) = &nested_classes {
        rendered_folded.reserve(folded.len());
        for unit in *folded {
            rendered_folded
                .push(render_folded_member_unit(*unit).ok_or(ClassWriteError::InvalidUnit)?);
        }
    }
    let mut derived = Vec::new();
    let mut emitter = ClassEmitter::new(budget);
    let header_range = emit_root_header(&mut emitter, header)?;
    for (kind, anchors) in header_origins {
        derived.push(MemberFamilyDerivedProjection {
            kind,
            start: header_range.start,
            end: header_range.end,
            anchors,
        });
    }
    for marker in body_markers {
        emitter.put_str(&indent(&format!("{marker}\n"), 1))?;
    }
    let mut positions = Vec::new();
    let has_body_item = emit_root_body(
        &mut emitter,
        header_range.start,
        enum_projection,
        fields,
        methods,
        &mut derived,
        |position| positions.push(position),
    )?;
    emit_root_stop_marker(
        &mut emitter,
        member_table,
        declared_methods,
        presented_methods,
        execution,
    )?;
    let rendered_nested = match nested_classes {
        RootNestedDeclarations::Siblings(siblings) => {
            RenderedNestedDeclarations::Siblings(siblings)
        }
        RootNestedDeclarations::DeclarationPair(pair) => {
            RenderedNestedDeclarations::DeclarationPair(pair)
        }
        RootNestedDeclarations::FoldedSiblings(_) => {
            RenderedNestedDeclarations::Siblings(&rendered_folded)
        }
    };
    let nested_group = emit_finish_root_class(
        &mut emitter,
        has_body_item,
        member,
        rendered_nested,
        &mut derived,
    )?;
    let written_bytes = emitter.written_bytes();
    let text = emitter.into_string();
    let map = ClassSourceMap::bind(&text, derived).ok_or(ClassWriteError::InvalidUnit)?;
    for position in positions {
        record(position);
    }
    Ok(WrittenRoot {
        text,
        header_range,
        nested_group,
        map,
        written_bytes,
    })
}

/// Spell one nested annotation and place it, or return nothing when its header has no source name.
///
/// `has_body_item` is the root's placement fact. The header is spelled by
/// [`crate::source_proof::nested_annotation_header`]; the block, separator and owner-then-child
/// anchor are then [`append_nested_annotation`]. A header that cannot be spelled publishes no text.
pub fn write_nested_annotation(
    unit: &NestedAnnotationUnit<'_>,
    has_body_item: bool,
) -> Option<(String, Vec<MemberFamilyDerivedProjection>)> {
    let facts = unit.header_facts;
    let header = crate::source_proof::nested_annotation_header(
        unit.simple_name,
        unit.access_flags,
        (
            facts.this_class,
            facts.flags,
            facts.super_class,
            facts.interfaces,
        ),
    )
    .ok()?;
    let mut text = String::new();
    let mut derived = Vec::new();
    append_nested_annotation(
        &mut text,
        has_body_item,
        &header,
        unit.method_text,
        unit.owner,
        unit.child,
        &mut derived,
    );
    Some((text, derived))
}

/// Append the annotation block, then anchor its whole span, closing brace included and final
/// newline excluded, to the owner first and the annotation child second. Ranges are coordinates
/// of `out` as this call receives it, so an empty buffer keeps them local. An element text without
/// a closing newline keeps its last line, so the closing brace directly follows that line.
fn append_nested_annotation(
    out: &mut String,
    has_body_item: bool,
    header: &str,
    method_text: &str,
    owner: &PhysicalDefinitionId,
    child: &PhysicalDefinitionId,
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) {
    if has_body_item {
        out.push('\n');
    }
    let start = out.len();
    out.push_str("    ");
    out.push_str(header);
    out.push_str(" {\n");
    for line in method_text.split_inclusive('\n') {
        out.push_str("    ");
        out.push_str(line);
    }
    out.push_str("    }");
    let end = out.len();
    out.push('\n');
    derived.push(MemberFamilyDerivedProjection {
        kind: MemberFamilyDerivedKind::NestedAnnotationDeclaration,
        start,
        end,
        anchors: vec![
            MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: owner.clone(),
            },
            MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: child.clone(),
            },
        ],
    });
}

/// Append one nested child after the separator its predecessor establishes, then rebase its table.
///
/// The child takes one leading newline iff `has_body_item`, separating it from a buffer that
/// already holds an item. `local_derived` ranges are shifted by the offset the text lands at, so an
/// empty buffer keeps them local to the child and a nonempty one places them in `out`'s frame.
pub fn append_nested_class<I>(
    out: &mut String,
    has_body_item: bool,
    text: &str,
    local_derived: I,
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) where
    I: IntoIterator<Item = MemberFamilyDerivedProjection>,
{
    if has_body_item {
        out.push('\n');
    }
    let offset = out.len();
    out.push_str(text);
    derived.extend(local_derived.into_iter().map(|mut entry| {
        entry.start += offset;
        entry.end += offset;
        entry
    }));
}

/// Append the two children one declaration pair places, in that order.
///
/// The first child follows what the buffer already holds the way a sibling does, so it takes one
/// leading newline iff `has_body_item`; the second always follows the first by exactly one newline,
/// whatever the buffer held. Each child's table is shifted by the byte offset at which its own text
/// is appended, so the two coordinates stay independent of one another. The ranges are coordinates
/// of `out` as this call receives it: an empty buffer keeps them local to the pair.
pub fn append_declaration_pair(
    out: &mut String,
    has_body_item: bool,
    [first, second]: [NestedClassSourceText; 2],
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) {
    append_nested_class(out, has_body_item, &first.text, first.derived, derived);
    append_nested_class(out, true, &second.text, second.derived, derived);
}

/// Render an already-proved nested enum, including its descendant chain.
///
/// Method spans keep byte equality; descendant spans keep the nonempty placement contract of
/// [`append_nested_descendant`]. A descendant that cannot be spelled refuses this enum too, and
/// nothing from this call is published.
pub fn write_nested_enum(unit: &NestedEnumUnit<'_>) -> Option<NestedClassSourceText> {
    let descendant = match unit.descendant {
        Some(descendant) => Some(write_nested_enum(descendant)?),
        None => None,
    };
    spell_nested_enum(unit, descendant.as_ref())
}

/// Spell one enum from its rows and one already-rendered descendant, the placement
/// [`write_nested_enum`] used before the descendant was itself a unit.
fn spell_nested_enum(
    unit: &NestedEnumUnit<'_>,
    descendant: Option<&NestedClassSourceText>,
) -> Option<NestedClassSourceText> {
    let header_facts = unit.header_facts;
    let projection = unit.projection;
    let flags = (header_facts.flags & !SOURCE_NESTED_ENUM_FLAGS)
        | (unit.access_flags & SOURCE_NESTED_ENUM_FLAGS);
    let header = crate::declaration::nested_member_class_header(
        unit.simple_name,
        header_facts.this_class,
        flags,
        header_facts.super_class,
        header_facts.interfaces,
    )?;
    let mut text = format!("    {header} {{\n");
    let own_start = "    ".len();
    let mut derived = Vec::new();
    let mut first = true;
    text.push_str(&indent(projection.constants_text.as_str(), 1));
    if !projection.constants_text.is_empty() {
        first = false;
    }
    for field in unit.fields {
        let field_index = field.index;
        let annotations = field.annotations;
        let field = &field.declaration;
        if field_index == projection.backing_field_index
            || projection.constant_field_indices.contains(&field_index)
        {
            continue;
        }
        if !first {
            text.push('\n');
        }
        first = false;
        for annotation in annotations {
            text.push_str(&indent(&format!("{annotation}\n"), 2));
        }
        let member = match field.declaration {
            Some(declaration) => declaration_member(declaration, field.markers),
            None => comment_member(field.markers),
        };
        text.push_str(&indent(&member, 1));
    }
    if let Some(initializer) = projection.initializer_text.as_deref() {
        if !first {
            text.push('\n');
        }
        first = false;
        text.push_str(&indent(initializer, 1));
    }
    let standalone_name = crate::names::source_class_name(header_facts.this_class.raw())
        .map(|full| full.rsplit('.').next().unwrap_or(&full).to_owned());
    for method in unit.methods {
        let method_index = method.index;
        let identity = method.identity;
        let physical_text = method.text;
        if let Some(constructor) = projection
            .constructor_texts
            .iter()
            .find(|constructor| constructor.member == method_index)
        {
            if !first {
                text.push('\n');
            }
            first = false;
            let constructor_text = if let Some(standalone) = standalone_name.as_deref()
                && standalone != unit.simple_name
                && let Some(tail) = constructor
                    .text
                    .strip_prefix(&format!("    private {standalone}("))
            {
                std::borrow::Cow::Owned(format!("    private {}({tail}", unit.simple_name))
            } else {
                std::borrow::Cow::Borrowed(constructor.text.as_str())
            };
            text.push_str(&indent(constructor_text.as_ref(), 1));
            continue;
        }
        if projection.implicit_method_indices.contains(&method_index)
            || (projection.initializer_text.is_some()
                && identity.name.0 == b"<clinit>"
                && identity.descriptor.0 == b"()V")
        {
            continue;
        }
        if !first {
            text.push('\n');
        }
        first = false;
        let Some(staged) = unit
            .staged_methods
            .iter()
            .find(|staged| staged.index == method_index)
        else {
            text.push_str(&indent(physical_text, 1));
            continue;
        };
        append_declaration_chunk(
            &mut text,
            staged.declaration.text,
            staged.declaration.derived,
            true,
            &mut derived,
            |entry| (entry.start, entry.end),
            |entry, start, end| {
                entry.start = start;
                entry.end = end;
            },
        )?;
    }
    if let Some(descendant) = descendant {
        if !first {
            text.push('\n');
        }
        append_nested_descendant(
            &mut text,
            &descendant.text,
            &descendant.derived,
            &mut derived,
            |entry| (entry.start, entry.end),
            |entry, start, end| {
                entry.start = start;
                entry.end = end;
            },
        )?;
    }
    text.push_str("    }\n");
    derived.push(MemberFamilyDerivedProjection {
        kind: MemberFamilyDerivedKind::NestedEnumDeclaration,
        start: own_start,
        end: text.len() - 1,
        anchors: unit.anchors.to_vec(),
    });
    Some(NestedClassSourceText { text, derived })
}

/// Render the complete narrow, generic or capture member family from already-proved slots.
///
/// The header, skipped capture row, hidden fields and omitted methods follow the flat family
/// text. A capture header anchors only the capture field; otherwise the class header anchors the
/// child then the root. A generic static header then records the signature and the bridge method
/// point over that same header. Hidden assert fields anchor only the field and end at the cursor
/// before this slot, which may still cover earlier fields. An ordinary constructor is renamed in
/// a cloned staged copy; every other staged method is appended as borrowed text.
pub fn render_narrow_member_unit(member: NarrowMemberUnit<'_>) -> Option<NestedClassSourceText> {
    let NarrowMemberUnit {
        simple_name,
        access_flags,
        header_facts,
        old_name,
        annotation_uses,
        child,
        root,
        capture_field_index,
        generic_static,
        fields,
        methods,
        hidden_fields,
        omitted_methods,
        staged_methods,
    } = member;
    let flags = (header_facts.flags & !SOURCE_NESTED_CLASS_FLAGS)
        | (access_flags & SOURCE_NESTED_CLASS_FLAGS);
    let mut out = String::new();
    let mut derived = Vec::new();
    for annotation in annotation_uses {
        out.push_str(&indent(&format!("{annotation}\n"), 1));
    }
    let (super_class, parameters, generic_interfaces) = match generic_static {
        // The generic family's closed certificate states this header completely: one unbounded
        // `T`, no superclass spelling (its physical `Object` is intentionally omitted) and
        // exactly `Comparable<Self<T>>`.
        Some(_) => (
            None,
            Some("T"),
            Some(vec![format!("java.lang.Comparable<{simple_name}<T>>")]),
        ),
        // Every other family branch spells the child's physical parents.
        None => (header_facts.super_class, None, None),
    };
    let class_header_declaration = crate::declaration::class_declaration_with_lexical_static(
        simple_name,
        header_facts.this_class,
        flags,
        access_flags & ACC_STATIC != 0,
        super_class,
        header_facts.interfaces,
        parameters,
        None,
        generic_interfaces.as_deref(),
    )?;
    let class_header = indent(&format!("{class_header_declaration} {{\n"), 1);
    let header_start = out.len();
    out.push_str(&class_header);
    if let Some(capture_field_index) = capture_field_index {
        let capture_field = fields
            .iter()
            .find(|field| field.index == capture_field_index)
            .expect("validated capture field");
        derived.push(MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::HiddenCaptureField,
            start: header_start,
            end: out.len() - 1,
            anchors: vec![MemberFamilyPhysicalAnchor::Field {
                field: capture_field.identity.clone(),
                index: capture_field_index,
            }],
        });
    } else {
        derived.push(MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MemberClassDeclaration,
            start: header_start,
            end: out.len() - 1,
            anchors: vec![
                MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: child.clone(),
                },
                MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: root.clone(),
                },
            ],
        });
    }
    if let Some(generic) = generic_static {
        derived.push(MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MemberGenericSignature,
            start: header_start,
            end: out.len() - 1,
            anchors: vec![MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: child.clone(),
            }],
        });
        derived.push(MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MemberMethodDeclaration,
            start: header_start,
            end: out.len() - 1,
            anchors: vec![MemberFamilyPhysicalAnchor::MethodPoint {
                method: generic.bridge.clone(),
                bci: generic.invoke_bci,
            }],
        });
    }
    let mut first = true;
    for field in fields {
        let field_index = field.index;
        if capture_field_index == Some(field_index) {
            continue;
        }
        if hidden_fields.contains(&field_index) {
            // The child's own assert projection hid this field; the nested rendering hides it
            // too, anchored beside the header its flat text anchored it on.
            derived.push(MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::HiddenAssertSwitchField,
                start: header_start,
                end: out.len() - 1,
                anchors: vec![MemberFamilyPhysicalAnchor::Field {
                    field: field.identity.clone(),
                    index: field_index,
                }],
            });
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        for annotation in field.annotations {
            out.push_str(&indent(&format!("{annotation}\n"), 2));
        }
        let text = match field.declaration {
            Some(_) if generic_static.is_some_and(|generic| generic.field_index == field_index) => {
                declaration_member(generic_static.unwrap().declaration, &[])
            }
            Some(declaration) => declaration_member(declaration, field.markers),
            None => comment_member(field.markers),
        };
        let field_start = out.len();
        out.push_str(&indent(&text, 1));
        if generic_static.is_some_and(|generic| generic.field_index == field_index) {
            derived.push(MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::MemberGenericSignature,
                start: field_start,
                end: out.len() - 1,
                anchors: vec![MemberFamilyPhysicalAnchor::Field {
                    field: field.identity.clone(),
                    index: field_index,
                }],
            });
        }
    }
    for method in methods {
        let method_index = method.index;
        let identity = method.identity;
        if generic_static.is_some_and(|generic| generic.bridge == identity) {
            continue;
        }
        // A member the child's own assert projection omitted (its switch line was all its
        // `<clinit>` held) carries no declaration here either, exactly as the child's flat text
        // omits it. Other first passes keep their members here as before: this channel reaches
        // the nested writer only beside the child's hidden fields.
        if !hidden_fields.is_empty() && omitted_methods.contains(&method_index) {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        if let Some(staged) = staged_methods.iter().find(|row| row.index == method_index) {
            let staged = &staged.declaration;
            if identity.name.0 == b"<init>" && capture_field_index.is_none() {
                let local_start = constructor_declaration_name_start(staged.text, old_name)?;
                let mut projected_text = staged.text.to_owned();
                let mut projected_derived = staged.derived.to_vec();
                let local_end = local_start + old_name.len();
                projected_text.replace_range(local_start..local_end, simple_name);
                projected_derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::MemberConstructorName,
                    start: local_start,
                    end: local_start + simple_name.len(),
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: identity.clone(),
                            bci: 0,
                        },
                        MemberFamilyPhysicalAnchor::ClassDefinition {
                            definition: child.clone(),
                        },
                    ],
                });
                append_declaration_chunk(
                    &mut out,
                    &projected_text,
                    &projected_derived,
                    true,
                    &mut derived,
                    |entry| (entry.start, entry.end),
                    |entry, start, end| {
                        entry.start = start;
                        entry.end = end;
                    },
                )?;
            } else {
                append_declaration_chunk(
                    &mut out,
                    staged.text,
                    staged.derived,
                    true,
                    &mut derived,
                    |entry| (entry.start, entry.end),
                    |entry, start, end| {
                        entry.start = start;
                        entry.end = end;
                    },
                )?;
            }
        } else {
            out.push_str(&indent(method.text, 1));
        }
    }
    out.push_str("    }\n");
    Some(NestedClassSourceText { text: out, derived })
}

/// Spell a nested member header from the caller's original physical declaration facts.
fn nested_static_member_header(
    simple_name: &str,
    access_flags: u16,
    non_sealed: bool,
    header_facts: crate::class_unit::model::NarrowMemberHeaderFacts<'_>,
    generic_type_parameters: Option<&str>,
    fold_targets: &[(&str, &str)],
) -> Option<String> {
    let crate::class_unit::model::NarrowMemberHeaderFacts {
        this_class,
        flags: physical_flags,
        super_class,
        interfaces,
    } = header_facts;
    let rewrite = |name: &str| -> String {
        fold_targets
            .iter()
            .find_map(|(pool, spelling)| (name == *pool).then(|| (*spelling).to_owned()))
            .unwrap_or_else(|| name.to_owned())
    };
    let flags =
        (physical_flags & !SOURCE_NESTED_CLASS_FLAGS) | (access_flags & SOURCE_NESTED_CLASS_FLAGS);
    let superclass = match super_class {
        Some(super_class) => Some(rewrite(&crate::names::source_class_name(
            super_class.raw(),
        )?)),
        None => None,
    };
    let rewritten_interfaces = interfaces
        .iter()
        .map(|interface| {
            crate::names::source_class_name(interface.raw()).map(|name| rewrite(&name))
        })
        .collect::<Option<Vec<_>>>()?;
    // A child whose own run projected its type-parameter header carries it verbatim: that
    // projection is the one Signature position this nested rebuild already spells every other
    // part of (row flags, physical parents), so the two spellings cannot diverge. The `static`
    // the lexical row states belongs to the declaration grammar, beside the other row flags, and
    // is therefore stated to the writer rather than inserted into the spelled header.
    crate::declaration::class_declaration_with_modifiers(
        simple_name,
        this_class,
        flags,
        access_flags & ACC_STATIC != 0,
        non_sealed,
        super_class,
        interfaces,
        generic_type_parameters,
        superclass.as_deref(),
        Some(&rewritten_interfaces),
    )
}

fn rewrite_fold_type(ty: &str, fold_targets: &[(&str, &str)]) -> String {
    let (element, suffix) = ty
        .split_once("[]")
        .map_or((ty, ""), |(element, _)| (element, &ty[element.len()..]));
    let rewritten = fold_targets
        .iter()
        .find_map(|(pool, spelling)| (element == *pool).then_some(*spelling))
        .unwrap_or(element);
    format!("{rewritten}{suffix}")
}

/// Spell a folded nested Java 17+ `record` header (omitting redundant `static`/`final` per JLS
/// §8.10, preserving exact visibility, and applying `fold_targets` to component & `implements`
/// types).
fn nested_record_header(
    simple_name: &str,
    access_flags: u16,
    proved: &ProvedRecord,
    fold_targets: &[(&str, &str)],
) -> Option<String> {
    const VISIBILITY_MASK: u16 = ACC_PUBLIC | ACC_PROTECTED | ACC_PRIVATE;
    if !matches!(
        &proved.nesting,
        RecordNesting::StaticMember {
            simple_name: proved_simple,
            member_access_flags,
            ..
        } if proved_simple == simple_name && *member_access_flags == access_flags
    ) {
        return None;
    }
    if proved.access_flags != (access_flags & VISIBILITY_MASK) {
        return None;
    }
    if crate::declaration::undeclarable_type_identifier(
        crate::SourceTarget::JAVA_17,
        simple_name.as_bytes(),
    )
    .is_some()
    {
        return None;
    }
    let visibility = match proved.access_flags {
        ACC_PUBLIC => "public ",
        ACC_PROTECTED => "protected ",
        ACC_PRIVATE => "private ",
        0 => "",
        _ => return None,
    };
    let mut declaration = format!("{visibility}record {simple_name}(");
    for (position, component) in proved.components.iter().enumerate() {
        if position > 0 {
            declaration.push_str(", ");
        }
        declaration.push_str(&rewrite_fold_type(component.ty.spell(), fold_targets));
        declaration.push(' ');
        declaration.push_str(&component.name);
    }
    declaration.push(')');
    if !proved.interfaces.is_empty() {
        declaration.push_str(" implements ");
        for (position, interface) in proved.interfaces.iter().enumerate() {
            if position > 0 {
                declaration.push_str(", ");
            }
            declaration.push_str(&rewrite_fold_type(interface, fold_targets));
        }
    }
    Some(declaration)
}

/// Render one folded nested member from already-proved slots and the first pass's retained text.
///
/// The header indent is excluded from the class anchor. Capture hiding wins over a hidden assert
/// field, and both stay on the header span. Staged member text wins over retained text, which
/// wins over the physical baseline. A constructor is renamed in a cloned copy; every other method
/// is appended from borrowed text. Ranges that begin at or after the old constructor name move
/// by the rename delta. A capture constructor also drops its first parameter and includes that
/// deletion in the same shift.
fn render_folded_member_unit(member: FoldedMemberUnit<'_>) -> Option<NestedClassSourceText> {
    let FoldedMemberUnit {
        simple_name,
        access_flags,
        non_sealed,
        header_facts,
        generic_type_parameters,
        old_name,
        annotation_uses,
        annotation_refusals,
        child,
        root,
        fields,
        field_texts,
        methods,
        method_texts,
        fold_targets,
        capture_field_index,
        omitted_methods,
        retained_markers,
        retained_member_texts,
        hidden_fields,
        folded_record,
    } = member;
    let class_header_declaration = if let Some(record) = folded_record {
        if capture_field_index.is_some() || non_sealed {
            return None;
        }
        nested_record_header(simple_name, access_flags, &record.proved, fold_targets)?
    } else {
        nested_static_member_header(
            simple_name,
            access_flags,
            non_sealed,
            header_facts,
            generic_type_parameters,
            fold_targets,
        )?
    };
    let mut text = String::new();
    let mut derived = Vec::new();
    for annotation in annotation_uses {
        text.push_str(&indent(&format!("{annotation}\n"), 1));
    }
    for refusal in annotation_refusals {
        text.push_str(&indent(
            &format!("// jarde: class annotation refused: {refusal}\n"),
            1,
        ));
    }
    let header_line = indent(&format!("{class_header_declaration} {{\n"), 1);
    let own_start = text.len() + "    ".len();
    text.push_str(&header_line);
    derived.push(MemberFamilyDerivedProjection {
        kind: MemberFamilyDerivedKind::MemberClassDeclaration,
        start: own_start,
        end: text.len() - 1,
        anchors: vec![
            MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: child.clone(),
            },
            MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: root.clone(),
            },
        ],
    });
    let hidden_span = (own_start, text.len() - 1);
    // The first pass's own marker lines — omitted helper and projection notes — sit directly
    // under the header, before any member, exactly where the flat unit placed them.
    for marker in retained_markers {
        text.push_str(&indent(&format!("{marker}\n"), 2));
    }
    let mut first = true;
    for field in fields {
        let field_index = field.index;
        // Component fields of a proved nested record are regenerated by javac from the record
        // header: omit them without recording a spurious `HiddenAssertSwitchField`.
        if folded_record.is_some_and(|record| record.proved.field_indices.contains(&field_index)) {
            continue;
        }
        if capture_field_index == Some(field_index) {
            // The synthetic capture field's declaration is hidden with its constructor
            // parameter: the fold's own text never names it, and the derived record keeps
            // the physical field it removed, anchored on the declaration it hides beside.
            derived.push(MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::HiddenCaptureField,
                start: hidden_span.0,
                end: hidden_span.1,
                anchors: vec![
                    MemberFamilyPhysicalAnchor::Field {
                        field: field.identity.clone(),
                        index: field_index,
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ],
            });
            continue;
        }
        if hidden_fields.contains(&field_index) {
            // The child's own assert projection proved its switch field rewritten; the fold's
            // nested rendering keeps that hiding, anchored beside the header as its flat text
            // was.
            derived.push(MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::HiddenAssertSwitchField,
                start: hidden_span.0,
                end: hidden_span.1,
                anchors: vec![
                    MemberFamilyPhysicalAnchor::Field {
                        field: field.identity.clone(),
                        index: field_index,
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ],
            });
            continue;
        }
        if !first {
            text.push('\n');
        }
        first = false;
        for annotation in field.annotations {
            text.push_str(&indent(&format!("{annotation}\n"), 2));
        }
        if let Some(projected) = field_texts
            .iter()
            .find(|projected| projected.index == field_index)
        {
            append_declaration_chunk(
                &mut text,
                projected.declaration.text,
                projected.declaration.derived,
                true,
                &mut derived,
                |entry| (entry.start, entry.end),
                |entry, start, end| {
                    entry.start = start;
                    entry.end = end;
                },
            )?;
        } else {
            let member = match field.declaration {
                Some(declaration) => declaration_member(declaration, field.markers),
                None => comment_member(field.markers),
            };
            text.push_str(&indent(&member, 1));
        }
    }
    for method in methods {
        let method_index = method.index;
        let method_identity = method.identity;
        if let Some(record) = folded_record {
            let is_generated_record_method = record.proved.accessor_indices.contains(&method_index)
                || method_index == record.proved.object_methods.equals_index
                || method_index == record.proved.object_methods.hash_code_index
                || method_index == record.proved.object_methods.to_string_index
                || matches!(
                    record.proved.canonical_constructor,
                    RecordCanonicalConstructor::Generated(idx) if idx == method_index
                );
            if is_generated_record_method {
                continue;
            }
        }
        // A member the first pass's projection omitted carries no declaration here either: its
        // uses were rewritten in the retained member texts, and the physical record stays in the
        // child's own report.
        if omitted_methods.contains(&method_index) {
            continue;
        }
        if !first {
            text.push('\n');
        }
        first = false;
        if let Some(record) = folded_record
            && matches!(
                record.proved.canonical_constructor,
                RecordCanonicalConstructor::Custom { index, .. } if index == method_index
            )
        {
            let custom = record.custom_constructor.as_ref()?;
            if custom.index != method_index {
                return None;
            }
            let (mut staged_text, mut staged_derived) = match method_texts
                .iter()
                .find(|projected| projected.index == method_index)
            {
                Some(staged) => (
                    staged.declaration.text.to_owned(),
                    staged.declaration.derived.to_vec(),
                ),
                None => (custom.text.clone(), Vec::new()),
            };
            let local_start =
                if let Some(at) = constructor_declaration_name_start(&staged_text, old_name) {
                    staged_text.replace_range(at..at + old_name.len(), simple_name);
                    shift_derived_ranges(
                        &mut staged_derived,
                        at + old_name.len(),
                        simple_name.len() as isize - old_name.len() as isize,
                    );
                    at
                } else {
                    constructor_declaration_name_start(&staged_text, simple_name)?
                };
            if !fold_targets.is_empty() && !record.proved.components.is_empty() {
                let list_start = local_start + simple_name.len() + "(".len();
                let list_end = scan_parameter_list(&staged_text, list_start, false)?;
                let mut rewritten_params = String::new();
                for (position, component) in record.proved.components.iter().enumerate() {
                    if position > 0 {
                        rewritten_params.push_str(", ");
                    }
                    rewritten_params
                        .push_str(&rewrite_fold_type(component.ty.spell(), fold_targets));
                    rewritten_params.push(' ');
                    rewritten_params.push_str(&component.name);
                }
                if staged_text[list_start..list_end] != rewritten_params {
                    let delta = rewritten_params.len() as isize - (list_end - list_start) as isize;
                    staged_text.replace_range(list_start..list_end, &rewritten_params);
                    shift_derived_ranges(&mut staged_derived, list_end, delta);
                }
            }
            staged_derived.push(MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::MemberConstructorName,
                start: local_start,
                end: local_start + simple_name.len(),
                anchors: vec![
                    MemberFamilyPhysicalAnchor::MethodPoint {
                        method: method_identity.clone(),
                        bci: 0,
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ],
            });
            append_declaration_chunk(
                &mut text,
                &staged_text,
                &staged_derived,
                true,
                &mut derived,
                |entry| (entry.start, entry.end),
                |entry, start, end| {
                    entry.start = start;
                    entry.end = end;
                },
            )?;
            continue;
        }
        // A member whose body the first pass projected keeps that projected text here — the
        // fold's own staged texts (method_texts) still win, because those are the ones carrying
        // the fold's re-spelled references.
        let MethodDeclaration {
            text: source_text,
            derived: source_derived,
        } = match method_texts
            .iter()
            .find(|projected| projected.index == method_index)
        {
            Some(staged) => MethodDeclaration {
                text: staged.declaration.text,
                derived: staged.declaration.derived,
            },
            None => MethodDeclaration {
                text: retained_member_texts
                    .iter()
                    .find(|projected| projected.member == method_index)
                    .map(|projected| projected.text.as_str())
                    .unwrap_or(method.text),
                derived: &[],
            },
        };
        if method_identity.name.0 == b"<init>" {
            let mut staged_text = source_text.to_owned();
            let mut staged_derived = source_derived.to_vec();
            let local_start = constructor_declaration_name_start(&staged_text, old_name)?;
            let local_end = local_start + old_name.len();
            staged_text.replace_range(local_start..local_end, simple_name);
            staged_derived.push(MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::MemberConstructorName,
                start: local_start,
                end: local_start + simple_name.len(),
                anchors: vec![
                    MemberFamilyPhysicalAnchor::MethodPoint {
                        method: method_identity.clone(),
                        bci: 0,
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ],
            });
            if capture_field_index.is_some() {
                // The synthetic first parameter leaves the constructor's source list: the
                // descriptor's first parameter is the proved Outer capture, and the capture
                // write that consumed it is already gone from the staged body. Derived ranges
                // the facade staged after this list move by exactly the bytes dropped, plus
                // the rename's own delta.
                let list_start = local_start + simple_name.len() + "(".len();
                let drop = top_level_parameter_end(&staged_text, list_start)?;
                let name_delta = simple_name.len() as isize - old_name.len() as isize;
                staged_text.replace_range(list_start..drop, "");
                shift_derived_ranges(
                    &mut staged_derived,
                    local_start + old_name.len(),
                    name_delta - (drop - list_start) as isize,
                );
                // The hidden capture write keeps the declaration header through the `{` after the
                // parameter list. A newline in that header, an unmatched list, or a missing `{`
                // refuses the fold instead of publishing a cut-off range.
                let header_end = constructor_header_end(&staged_text, list_start)?;
                if staged_text.as_bytes()[local_start..header_end - 1].contains(&b'\n') {
                    return None;
                }
                for entry in staged_derived.iter_mut() {
                    if entry.kind == MemberFamilyDerivedKind::HiddenCaptureWrite {
                        entry.start = entry.start.min(header_end);
                        entry.end = header_end;
                    }
                }
                // With the capture parameter gone, the surviving anchor runs from the constructor
                // name to the parameter list's opening `(` when parameters remain, or through
                // the empty list's `)` otherwise; it never covers a retained parameter's type.
                let anchor_end = if staged_text.as_bytes().get(list_start) == Some(&b')') {
                    list_start + ")".len()
                } else {
                    list_start
                };
                staged_derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::HiddenConstructorParameter,
                    start: local_start,
                    end: anchor_end,
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::ConstructorParameter {
                            method: method_identity.clone(),
                            index: 0,
                        },
                        MemberFamilyPhysicalAnchor::ClassDefinition {
                            definition: child.clone(),
                        },
                    ],
                });
            } else {
                // The constructor-name range starts on the old name and already ends on the new
                // one, so the cutoff at the old name's end leaves it unmoved.
                shift_derived_ranges(
                    &mut staged_derived,
                    local_start + old_name.len(),
                    simple_name.len() as isize - old_name.len() as isize,
                );
            }
            append_declaration_chunk(
                &mut text,
                &staged_text,
                &staged_derived,
                true,
                &mut derived,
                |entry| (entry.start, entry.end),
                |entry, start, end| {
                    entry.start = start;
                    entry.end = end;
                },
            )?;
        } else {
            append_declaration_chunk(
                &mut text,
                source_text,
                source_derived,
                true,
                &mut derived,
                |entry| (entry.start, entry.end),
                |entry, start, end| {
                    entry.start = start;
                    entry.end = end;
                },
            )?;
        }
    }
    text.push_str("    }\n");
    Some(NestedClassSourceText { text, derived })
}

/// Byte index of `old_name` on a constructor declaration, or `None` when that line is not the shape
/// this writer renames.
///
/// Lines that begin with `    @` and end in a newline are annotations and are skipped. What remains
/// must begin with `    `, then optionally `public `, `protected ` or `private `, then exactly
/// `{old_name}(`. A later occurrence in the body is not a declaration.
fn constructor_declaration_name_start(text: &str, old_name: &str) -> Option<usize> {
    let mut skipped = 0;
    while let Some(rest) = text.get(skipped..) {
        if !rest.starts_with("    @") {
            break;
        }
        let Some(newline) = rest.find('\n') else {
            break;
        };
        skipped += newline + 1;
    }
    let after_indent = text.get(skipped..)?.strip_prefix("    ")?;
    let visibility = ["public ", "protected ", "private "]
        .into_iter()
        .find(|word| after_indent.starts_with(word))
        .unwrap_or("");
    let name_at = skipped + 4 + visibility.len();
    let declared = text.get(name_at..)?;
    (declared.starts_with(old_name) && declared.as_bytes().get(old_name.len()) == Some(&b'('))
        .then_some(name_at)
}

/// Shared scanner over a constructor's parenthesized parameter list starting at `open` (just after
/// `(`). When `stop_at_comma` is true, returns the end of the first top-level parameter (past `,`
/// and optional single space, or at the closing `)`). Otherwise returns the index of the matching
/// closing `)`.
fn scan_parameter_list(text: &str, open: usize, stop_at_comma: bool) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 1isize;
    let mut angles = 0isize;
    let mut index = open;
    let mut literal: Option<u8> = None;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(quote) = literal {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == quote {
                literal = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            literal = Some(byte);
        } else {
            match byte {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                b'<' => angles += 1,
                b'>' => angles -= 1,
                b',' if stop_at_comma && depth == 1 && angles == 0 => {
                    let mut end = index + 1;
                    if bytes.get(end) == Some(&b' ') {
                        end += 1;
                    }
                    return Some(end);
                }
                _ => {}
            }
        }
        index += 1;
    }
    None
}

fn top_level_parameter_end(text: &str, open: usize) -> Option<usize> {
    scan_parameter_list(text, open, true)
}

/// Byte just past the `{` that opens a constructor body after its parameter list closes.
fn constructor_header_end(text: &str, list_start: usize) -> Option<usize> {
    let close = scan_parameter_list(text, list_start, false)?;
    let bytes = text.as_bytes();
    let mut body = close + 1;
    if bytes.get(body) == Some(&b' ') {
        body += 1;
    }
    (bytes.get(body) == Some(&b'{')).then_some(body + 1)
}

/// Move every derived range that begins at or after `from` by `delta` byte positions.
fn shift_derived_ranges(derived: &mut [MemberFamilyDerivedProjection], from: usize, delta: isize) {
    for entry in derived.iter_mut() {
        if entry.start >= from {
            entry.start = (entry.start as isize + delta).max(0) as usize;
            entry.end = (entry.end as isize + delta).max(0) as usize;
        }
    }
}

/// The name of the member table one stop happened in.
fn member_table_phase_name(phase: MemberTablePhase) -> &'static str {
    match phase {
        MemberTablePhase::Fields => "fields",
        MemberTablePhase::Methods => "methods",
    }
}

/// Append the root class's reliable-prefix stop marker, if the class file or the request states one.
///
/// A member-table stop states its own position and code and overrides any count: what the members
/// behind the stop are was never read, so no count of them is stated. Without one, a declared
/// method count above the presented count states the request's stop. The marker is separated from
/// the members above by one newline, indented one level (a multi-line reason keeps its indentation
/// and an empty internal line stays empty), and terminated by a newline. Nothing is written when
/// neither fact states a stop.
fn emit_root_stop_marker(
    emitter: &mut ClassEmitter<'_>,
    member_table: Option<&MemberTableStop>,
    declared_methods: u64,
    presented_methods: u64,
    execution: &ExecutionReport,
) -> Result<(), ClassWriteError> {
    let marker = match member_table {
        // The walk stopped inside a member record: the stop's own code and position are what the
        // bytes say; the members above are the reliable prefix and nothing else is listed.
        Some(stop) => format!(
            "// jarde: the class file's member table stopped at {}[{}] ({}); the members above are \
             the reliable prefix and this presentation lists no others",
            member_table_phase_name(stop.phase),
            stop.index,
            crate::comment_text(&stop.code)
        ),
        None if presented_methods < declared_methods => format!(
            "// jarde: the class file declares {declared_methods} method record(s) and \
             {presented_methods} were presented: the request stopped before the rest ({})",
            source_stop_code(execution).unwrap_or_else(|| "reason not stated".to_owned())
        ),
        None => return Ok(()),
    };
    emitter.put_char('\n')?;
    emitter.put_str(&indent(&format!("{marker}\n"), 1))
}

fn emit_root_method(
    emitter: &mut ClassEmitter<'_>,
    declaration: MethodDeclaration<'_>,
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) -> Result<(), ClassWriteError> {
    // A flat copy shifts each local range by the cursor. A reversed range stays reversed, so the
    // body refuses before the method cursor is recorded. A range that only splits a character is
    // still one placed byte and is not a refusal.
    if declaration
        .derived
        .iter()
        .any(|entry| entry.start > entry.end)
    {
        return Err(ClassWriteError::InvalidUnit);
    }
    emit_flat_declaration(emitter, declaration.text, declaration.derived, derived)
}

fn emit_flat_declaration(
    emitter: &mut ClassEmitter<'_>,
    text: &str,
    local_derived: &[MemberFamilyDerivedProjection],
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) -> Result<(), ClassWriteError> {
    let offset = emitter.pos();
    emitter.put_str(text)?;
    for entry in local_derived {
        let mut relocated = entry.clone();
        relocated.start = offset + entry.start;
        relocated.end = offset + entry.end;
        derived.push(relocated);
    }
    Ok(())
}

fn append_flat_declaration(
    out: &mut String,
    text: &str,
    local_derived: &[MemberFamilyDerivedProjection],
    derived: &mut Vec<MemberFamilyDerivedProjection>,
) -> Option<()> {
    append_declaration_chunk(
        out,
        text,
        local_derived,
        false,
        derived,
        |entry| (entry.start, entry.end),
        |entry, start, end| {
            entry.start = start;
            entry.end = end;
        },
    )
}

pub(crate) fn append_declaration_chunk<D: Clone>(
    out: &mut String,
    text: &str,
    local_derived: &[D],
    nested: bool,
    derived: &mut Vec<D>,
    range: impl Fn(&D) -> (usize, usize),
    set_range: impl Fn(&mut D, usize, usize),
) -> Option<()> {
    let offset = out.len();
    let spans = if nested {
        Some(append_indented(
            out,
            text,
            local_derived.iter().map(&range),
        )?)
    } else {
        out.push_str(text);
        None
    };
    for (index, entry) in local_derived.iter().enumerate() {
        let (start, end) = if let Some(spans) = &spans {
            let (local_len, placed) = &spans[index];
            // All source bytes were copied verbatim. A length mismatch means padding
            // separated the boundaries, or an empty range straddled that padding.
            if placed.end.checked_sub(placed.start) != Some(*local_len) {
                return None;
            }
            (placed.start, placed.end)
        } else {
            let (start, end) = range(entry);
            (offset + start, offset + end)
        };
        let mut entry = entry.clone();
        set_range(&mut entry, start, end);
        derived.push(entry);
    }
    Some(())
}

/// Append one indented descendant block and rebase its own records onto the emitted text.
///
/// The ranges need no byte equality with their source: indenting inserts padding, and a span
/// that crosses lines keeps the padding written between its boundaries. A range is refused
/// when it is empty, reverses, or splits a UTF-8 character: the walk's `str::get` rejects the
/// latter two, and a zero-width source range places its start after a line's padding but its
/// end before it, so the placed span comes back reversed. Nothing is published until every
/// placed span is nonempty; `out` then still carries the text walked so far, and the caller
/// discards its own trial buffer.
pub(crate) fn append_nested_descendant<D: Clone>(
    out: &mut String,
    text: &str,
    local_derived: &[D],
    derived: &mut Vec<D>,
    range: impl Fn(&D) -> (usize, usize),
    set_range: impl Fn(&mut D, usize, usize),
) -> Option<()> {
    let spans = append_indented(out, text, local_derived.iter().map(&range))?;
    if spans.iter().any(|(_, placed)| placed.is_empty()) {
        return None;
    }
    for (entry, (_, placed)) in local_derived.iter().zip(spans) {
        let mut entry = entry.clone();
        set_range(&mut entry, placed.start, placed.end);
        derived.push(entry);
    }
    Some(())
}

struct Boundary {
    local: usize,
    span: usize,
    exclusive_end: bool,
}

/// Append a nested method in one line walk, projecting only its selected boundaries.
fn append_indented(
    out: &mut String,
    text: &str,
    ranges: impl ExactSizeIterator<Item = (usize, usize)>,
) -> Option<Vec<(usize, Range<usize>)>> {
    let mut spans = Vec::with_capacity(ranges.len());
    let mut boundaries = Vec::with_capacity(2 * ranges.len());
    for (span, (start, end)) in ranges.enumerate() {
        let source = text.get(start..end)?;
        spans.push((source.len(), start..end));
        boundaries.push(Boundary {
            local: start,
            span,
            exclusive_end: false,
        });
        boundaries.push(Boundary {
            local: end,
            span,
            exclusive_end: true,
        });
    }
    boundaries.sort_unstable_by_key(|boundary| boundary.local);
    let mut boundaries = boundaries.into_iter().peekable();
    let mut local_start = 0;
    for line in text.split_inclusive('\n') {
        let before_pad = out.len();
        if line != "\n" {
            out.push_str("    ");
        }
        let after_pad = out.len();
        let local_end = local_start + line.len();
        while let Some(boundary) = boundaries.next_if(|boundary| boundary.local < local_end) {
            let placed = if boundary.exclusive_end && boundary.local == local_start {
                before_pad
            } else {
                after_pad + (boundary.local - local_start)
            };
            place_boundary(&mut spans[boundary.span].1, boundary, placed);
        }
        out.push_str(line);
        local_start = local_end;
    }
    for boundary in boundaries {
        place_boundary(&mut spans[boundary.span].1, boundary, out.len());
    }
    Some(spans)
}

fn place_boundary(range: &mut Range<usize>, boundary: Boundary, placed: usize) {
    if boundary.exclusive_end {
        range.end = placed;
    } else {
        range.start = placed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_map::MemberFamilyDerivedKind;
    use crate::source_proof::{indent, indented_offset};
    use jarde_reader::model::{JvmBytes, PhysicalMethodId};

    fn append_root_body<'a>(
        out: &mut String,
        header_start: usize,
        enum_projection: Option<&ClassSourceEnumProjectionTexts>,
        fields: impl Iterator<Item = (u64, RootFieldDisposition<'a>)>,
        methods: impl Iterator<Item = (u64, SlotDisposition<'a>)>,
        derived: &mut Vec<MemberFamilyDerivedProjection>,
        record: impl FnMut(RootBodyPosition),
    ) -> Option<bool> {
        let mut emitter = ClassEmitter::new(None);
        emitter.put_str(out).expect("unbudgeted emitter");
        let has_item = emit_root_body(
            &mut emitter,
            header_start,
            enum_projection,
            fields,
            methods,
            derived,
            record,
        )
        .ok()?;
        *out = emitter.into_string();
        Some(has_item)
    }

    fn finish_root_class(
        out: String,
        has_body_item: bool,
        member: Option<NestedClassSourceText>,
        nested_classes: RenderedNestedDeclarations<'_>,
        derived: &mut Vec<MemberFamilyDerivedProjection>,
    ) -> (String, Range<usize>) {
        let mut emitter = ClassEmitter::new(None);
        emitter.put_str(&out).expect("unbudgeted emitter");
        let group =
            emit_finish_root_class(&mut emitter, has_body_item, member, nested_classes, derived)
                .expect("unbudgeted finish");
        (emitter.into_string(), group)
    }

    /// One nested child whose single derived range marks `needle` inside its own text.
    fn nested_child(text: &str, needle: &str) -> NestedClassSourceText {
        let start = text
            .find(needle)
            .expect("the marker names child-local text");
        NestedClassSourceText {
            text: text.to_owned(),
            derived: vec![MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::MemberMethodDeclaration,
                start,
                end: start + needle.len(),
                anchors: Vec::new(),
            }],
        }
    }

    #[test]
    fn sibling_children_all_follow_the_root_body_item() {
        let children = [
            nested_child("class 一 {\n    void 甲() {}\n}\n", "void 甲"),
            nested_child("class 二 {\n    void b() {}\n}\n", "void b"),
        ];
        let needles = ["void 甲", "void b"];
        // A root that placed no item ends its opening line, one that placed an item ends on that
        // item's own text; both prefixes carry multibyte text, so a placed range is a byte range.
        for (has_body_item, prefix) in [
            (false, "// 前缀\nclass Root {\n"),
            (true, "// 前缀\nclass Root {\n    void 根() {}\n"),
        ] {
            let mut derived = Vec::new();
            let (out, group) = finish_root_class(
                prefix.to_owned(),
                has_body_item,
                None,
                RenderedNestedDeclarations::Siblings(&children),
                &mut derived,
            );
            let expected = if has_body_item {
                format!("{prefix}\n{}\n{}", children[0].text, children[1].text)
            } else {
                format!("{prefix}{}{}", children[0].text, children[1].text)
            } + "}\n";
            assert_eq!(out, expected, "has_body_item {has_body_item}");
            assert_eq!(
                &out[group.clone()],
                &expected[prefix.len()..expected.len() - 2],
                "the group carries its separators and trailing newlines, not the closing brace"
            );
            assert_eq!(group.start, prefix.len());
            assert_eq!(derived.len(), children.len());
            for (entry, needle) in derived.iter().zip(&needles) {
                assert_eq!(out.get(entry.start..entry.end), Some(*needle));
            }
        }
    }

    #[test]
    fn optional_member_opens_the_returned_group() {
        let child = nested_child("class 子 {\n    void c() {}\n}\n", "void c");
        let member_text = "class 员 {\n    void m() {}\n}\n";
        for (has_body_item, prefix) in [
            (false, "// 前缀\nclass Root {\n"),
            (true, "// 前缀\nclass Root {\n    void 根() {}\n"),
        ] {
            let expected = if has_body_item {
                format!("{prefix}\n{member_text}\n{}", child.text)
            } else {
                format!("{prefix}{member_text}{}", child.text)
            } + "}\n";
            let mut derived = Vec::new();
            let (out, group) = finish_root_class(
                prefix.to_owned(),
                has_body_item,
                Some(nested_child(member_text, "void m")),
                RenderedNestedDeclarations::Siblings(std::slice::from_ref(&child)),
                &mut derived,
            );
            assert_eq!(out, expected, "has_body_item {has_body_item}");
            assert_eq!(
                &out[group],
                expected[prefix.len()..].strip_suffix("}\n").unwrap(),
                "the group opens at the member and stops before the closing brace"
            );
            assert_eq!(derived.len(), 2);
            for (entry, needle) in derived.iter().zip(["void m", "void c"]) {
                assert_eq!(out.get(entry.start..entry.end), Some(needle));
            }
        }
        let mut derived = Vec::new();
        let (out, group) = finish_root_class(
            "class Root {\n".to_owned(),
            false,
            None,
            RenderedNestedDeclarations::Siblings(&[]),
            &mut derived,
        );
        assert_eq!(group, "class Root {\n".len().."class Root {\n".len());
        assert_eq!(out, "class Root {\n}\n");
        assert!(derived.is_empty());
    }

    #[test]
    fn declaration_pair_separates_its_children_by_one_newline_whatever_the_body_placed() {
        for (has_body_item, prefix) in [
            (false, "// 前缀\nclass Root {\n"),
            (true, "// 前缀\nclass Root {\n    void 根() {}\n"),
        ] {
            let first = nested_child("class 一 {\n    void 甲() {}\n}\n", "void 甲");
            let second = nested_child("class 二 {\n    void b() {}\n}\n", "void b");
            let expected = if has_body_item {
                format!("{prefix}\n{}\n{}", first.text, second.text)
            } else {
                format!("{prefix}{}\n{}", first.text, second.text)
            } + "}\n";
            let mut derived = Vec::new();
            let (out, group) = finish_root_class(
                prefix.to_owned(),
                has_body_item,
                None,
                RenderedNestedDeclarations::DeclarationPair([first, second]),
                &mut derived,
            );
            assert_eq!(out, expected, "has_body_item {has_body_item}");
            assert_eq!(
                &out[group],
                expected[prefix.len()..].strip_suffix("}\n").unwrap()
            );
            assert_eq!(derived.len(), 2);
            for (entry, needle) in derived.iter().zip(["void 甲", "void b"]) {
                assert_eq!(
                    out.get(entry.start..entry.end),
                    Some(needle),
                    "each child's own table is rebased to its own appended text"
                );
            }
        }
    }

    #[test]
    fn root_callback_reports_visible_slots_and_the_cursor_before_methods() {
        let header = "class Root {\n";
        let first = "void 甲() {}";
        let second = "void 😀() {}";
        let mut out = header.to_owned();
        let mut derived = Vec::new();
        let mut recorded = Vec::new();
        let placed = append_root_body(
            &mut out,
            header.len(),
            None,
            std::iter::empty(),
            [
                (3, SlotDisposition::PhysicalBaseline(first)),
                (5, SlotDisposition::HiddenByProof),
                (8, SlotDisposition::PhysicalBaseline(second)),
            ]
            .into_iter(),
            &mut derived,
            |position| recorded.push(position),
        );
        assert_eq!(placed, Some(true));
        // The physical indices 3, 5 and 8 are not the written rows, and the hidden slot leaves
        // no separator behind: exactly one newline stands between the two declarations.
        assert_eq!(out, format!("{header}{first}\n{second}"));
        let second_start = header.len() + first.len() + 1;
        assert_eq!(out.get(second_start - 1..second_start), Some("\n"));
        assert_eq!(
            recorded,
            [
                RootBodyPosition::BeforeMethods(header.len()),
                RootBodyPosition::Method {
                    index: 3,
                    range: header.len()..header.len() + first.len(),
                },
                RootBodyPosition::Method {
                    index: 8,
                    range: second_start..second_start + second.len(),
                },
            ]
        );
    }

    #[test]
    fn root_field_callback_bounds_annotations_and_declaration_after_a_skipped_slot() {
        let header = "class Root {\n";
        let annotation = "@Déprecated";
        let mut out = header.to_owned();
        let mut derived = Vec::new();
        let mut recorded = Vec::new();
        let placed = append_root_body(
            &mut out,
            header.len(),
            None,
            [
                (1, RootFieldDisposition::OmittedByEnum),
                (
                    4,
                    RootFieldDisposition::Visible {
                        annotations: &[annotation.to_owned()],
                        declaration: FieldDeclaration::Physical(PhysicalFieldDeclaration {
                            declaration: Some("int 甲"),
                            markers: &[],
                        }),
                    },
                ),
                (6, RootFieldDisposition::OmittedByEnum),
                (
                    9,
                    RootFieldDisposition::Visible {
                        annotations: &[],
                        declaration: FieldDeclaration::Projected(ProjectedFieldDeclaration {
                            text: "    String 😀;\n",
                            derived: &[],
                        }),
                    },
                ),
            ]
            .into_iter(),
            std::iter::empty(),
            &mut derived,
            |position| recorded.push(position),
        );
        assert_eq!(placed, Some(true));
        assert_eq!(
            out,
            format!("{header}    {annotation}\n    int 甲;\n\n    String 😀;\n")
        );
        let separator = header.len() + "    ".len() + annotation.len() + 1 + "    int 甲;\n".len();
        let second = separator + 1;
        let end = second + "    String 😀;\n".len();
        assert_eq!(
            recorded,
            [
                RootBodyPosition::Field {
                    index: 4,
                    range: header.len()..separator,
                },
                RootBodyPosition::Field {
                    index: 9,
                    range: second..end,
                },
                RootBodyPosition::BeforeMethods(end),
            ]
        );
        assert_eq!(out.get(separator..second), Some("\n"));
        assert_eq!(
            out.get(header.len()..separator),
            Some("    @Déprecated\n    int 甲;\n")
        );
        assert_eq!(out.get(second..end), Some("    String 😀;\n"));
        assert_eq!(out.get(end..), Some(""));
    }

    #[test]
    fn root_body_states_the_cursor_before_methods_without_any_method() {
        let mut out = String::new();
        let mut derived = Vec::new();
        let mut recorded = Vec::new();
        let placed = append_root_body(
            &mut out,
            0,
            None,
            std::iter::empty(),
            std::iter::empty(),
            &mut derived,
            |position| recorded.push(position),
        );
        assert_eq!(placed, Some(false));
        assert_eq!(recorded, [RootBodyPosition::BeforeMethods(0)]);
    }

    #[test]
    fn root_field_projection_checks_local_utf8_ranges_before_placement() {
        for (start, end, expected) in [
            (0, 2, Some((4, 6))),
            (2, 2, Some((6, 6))),
            (1, 2, None),
            (0, 1, None),
            (2, 0, None),
            (0, 3, None),
        ] {
            let local = MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::StaticMemberTypeReference,
                start,
                end,
                anchors: Vec::new(),
            };
            let projection = ProjectedFieldDeclaration {
                text: "é",
                derived: &[local],
            };
            let mut out = "pre\n".to_owned();
            let mut placed = Vec::new();
            let result = projection.append_to(&mut out, &mut placed);
            assert_eq!(result, expected.map(|_| ()));
            assert_eq!(
                placed.first().map(|entry| (entry.start, entry.end)),
                expected,
            );
            if expected.is_some() {
                assert_eq!(out, "pre\né");
            }
        }
    }

    #[test]
    fn nested_chunk_matches_previous_placement_across_byte_boundaries() {
        let prefix = "prefix\n";
        for text in ["", "\n\n", "é\n\n \n漢\n😀", "é\n\n漢\n"] {
            let expected_text = format!("{prefix}{}", indent(text, 1));
            for start in 0..=text.len() {
                for end in start..=text.len() {
                    let expected = (|| {
                        let original = text.get(start..end)?;
                        let start = prefix.len() + indented_offset(text, start, 1, false)?;
                        let end = prefix.len() + indented_offset(text, end, 1, true)?;
                        (expected_text.get(start..end) == Some(original)).then_some((start, end))
                    })();
                    let mut out = prefix.to_owned();
                    let mut placed = Vec::new();
                    let result = append_declaration_chunk(
                        &mut out,
                        text,
                        &[(start, end)],
                        true,
                        &mut placed,
                        |range| *range,
                        |range, start, end| *range = (start, end),
                    );
                    assert_eq!(
                        result.is_some(),
                        expected.is_some(),
                        "{text:?} {start}..{end}"
                    );
                    assert_eq!(placed, expected.into_iter().collect::<Vec<_>>());
                    if result.is_some() {
                        assert_eq!(out, expected_text);
                    }
                }
            }
        }
    }

    #[test]
    fn nested_chunk_keeps_report_order_for_unsorted_shared_boundaries() {
        let mut out = "p".to_owned();
        let mut placed = Vec::new();
        assert_eq!(
            append_declaration_chunk(
                &mut out,
                "é\n\n漢\n",
                &[(4, 7), (0, 4), (2, 4), (4, 8), (0, 2)],
                true,
                &mut placed,
                |range| *range,
                |range, start, end| *range = (start, end),
            ),
            Some(())
        );
        assert_eq!(out, "p    é\n\n    漢\n");
        assert_eq!(placed, [(13, 16), (5, 9), (7, 9), (13, 17), (5, 7)]);
    }

    #[test]
    fn nested_descendant_keeps_padding_inside_multiline_spans_and_refuses_broken_ranges() {
        let text = "é\n\nf\n";
        let mut out = "p".to_owned();
        let mut placed = Vec::new();
        assert_eq!(
            append_nested_descendant(
                &mut out,
                text,
                &[(4, 6), (0, 5)],
                &mut placed,
                |range| *range,
                |range, start, end| *range = (start, end),
            ),
            Some(())
        );
        assert_eq!(out, "p    é\n\n    f\n");
        // The first record starts after the last line's indentation. The second crosses that
        // indentation and retains it; source record order is preserved.
        assert_eq!(placed, [(13, 15), (5, 14)]);
        assert_eq!(out.get(5..14), Some("é\n\n    f"));
        for range in [(0, 0), (2, 2), (4, 4), (1, 2), (1, 3), (2, 1)] {
            let mut placed = Vec::new();
            assert_eq!(
                append_nested_descendant(
                    &mut "p".to_owned(),
                    text,
                    &[range],
                    &mut placed,
                    |range| *range,
                    |range, start, end| *range = (start, end),
                ),
                None,
                "{range:?}"
            );
            assert!(placed.is_empty());
        }
    }

    use jarde_reader::budget::UsageSnapshot;
    use jarde_reader::model::{
        ClassBytesId, Digest, ExecutionReport, JvmString, PhysicalClassLocation,
        PhysicalDefinitionId, PhysicalVariant, SnapshotId,
    };

    use crate::class_unit::model::{
        MethodDeclaration, NarrowMemberHeaderFacts, NarrowMemberMethod, NarrowMemberStagedMethod,
    };

    fn root_unit<'a>(
        this_class: &'a JvmString,
        execution: &'a ExecutionReport,
        declared_methods: u64,
        presented_methods: u64,
    ) -> RootClassUnit<'a> {
        RootClassUnit {
            header: RootClassHeader {
                this_class,
                name: "Root",
                declaration: "class Root",
                annotation_uses: &[],
                annotation_refusals: &[],
                generic_signature: None,
                generic_refusal: None,
            },
            body_markers: &[],
            enum_projection: None,
            member_table: None,
            declared_methods,
            presented_methods,
            execution,
            member: None,
            nested_classes: RootNestedDeclarations::Siblings(&[]),
        }
    }

    #[test]
    fn invalid_body_projection_returns_none_without_publishing_header_origins() {
        let this_class = JvmString::from_unicode("demo/Root");
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        // A root method is copied flat, then each local range is shifted by the cursor. `1..0`
        // reverses, so the shifted end is before the shifted start and the body refuses before
        // the method cursor is recorded. A split of `é` still places one byte and does not refuse.
        let broken = MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MemberMethodDeclaration,
            start: 1,
            end: 0,
            anchors: Vec::new(),
        };
        // A projected field checks the local range against its text before any byte is appended.
        // `0..1` splits `é`, so `append_to` refuses and the field cursor is never recorded.
        let field = MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::StaticMemberTypeReference,
            start: 0,
            end: 1,
            anchors: Vec::new(),
        };
        let mut caller = Vec::new();
        let mut method_recorded = Vec::new();
        let method = write_root_class(
            root_unit(&this_class, &execution, 1, 1),
            std::iter::once((MemberFamilyDerivedKind::HiddenOuterSuperBridge, Vec::new())),
            std::iter::empty(),
            std::iter::once((
                1,
                SlotDisposition::ProjectedDeclaration(MethodDeclaration {
                    text: "é",
                    derived: std::slice::from_ref(&broken),
                }),
            )),
            |position| method_recorded.push(position),
        );
        assert!(method.is_none());
        caller.extend(
            method
                .into_iter()
                .flat_map(|written| written.map.records().to_vec()),
        );
        assert!(caller.is_empty());
        assert!(method_recorded.is_empty());

        let mut field_recorded = Vec::new();
        let field_write = write_root_class(
            root_unit(&this_class, &execution, 0, 0),
            std::iter::once((MemberFamilyDerivedKind::HiddenAccessBridge, Vec::new())),
            std::iter::once((
                4,
                RootFieldDisposition::Visible {
                    annotations: &[],
                    declaration: FieldDeclaration::Projected(ProjectedFieldDeclaration {
                        text: "é",
                        derived: std::slice::from_ref(&field),
                    }),
                },
            )),
            std::iter::empty(),
            |position| field_recorded.push(position),
        );
        assert!(field_write.is_none());
        caller.extend(
            field_write
                .into_iter()
                .flat_map(|written| written.map.records().to_vec()),
        );
        assert!(caller.is_empty());
        assert!(field_recorded.is_empty());
    }

    #[test]
    fn class_source_map_binds_a_scalar_and_refuses_a_split() {
        let record = |end| MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::MemberMethodDeclaration,
            start: 0,
            end,
            anchors: Vec::new(),
        };
        assert!(ClassSourceMap::bind("é", vec![record(1)]).is_none());
        let map = ClassSourceMap::bind("é", vec![record(2)]).expect("é is one scalar");
        let bound = &map.records()[0];
        assert_eq!("é".get(bound.start..bound.end), Some("é"));
        assert_eq!(map.digest(), *blake3::hash("é".as_bytes()).as_bytes());
        let empty = ClassSourceMap::default();
        assert_eq!(empty.digest(), *blake3::hash(b"").as_bytes());
        assert_ne!(empty.digest(), [0; 32]);
        let rebound = ClassSourceMap::bind("x", Vec::new()).expect("an empty record list binds");
        assert_ne!(rebound.digest(), map.digest());
        assert_eq!(rebound.digest(), *blake3::hash(b"x").as_bytes());
    }

    fn definition(digest: &str) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId("narrow-member".to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest(digest.to_owned()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn narrow_member<'a>(
        simple_name: &'a str,
        this_class: &'a JvmString,
        super_class: Option<&'a JvmString>,
        child: &'a PhysicalDefinitionId,
        root: &'a PhysicalDefinitionId,
    ) -> NarrowMemberUnit<'a> {
        const ACC_PUBLIC: u16 = 0x0001;
        const ACC_STATIC: u16 = 0x0008;
        const ACC_SUPER: u16 = 0x0020;
        NarrowMemberUnit {
            simple_name,
            access_flags: ACC_PUBLIC | ACC_STATIC,
            header_facts: NarrowMemberHeaderFacts {
                this_class,
                flags: ACC_PUBLIC | ACC_STATIC | ACC_SUPER,
                super_class,
                interfaces: &[],
            },
            old_name: "Outer$Child",
            annotation_uses: &[],
            child,
            root,
            capture_field_index: None,
            generic_static: None,
            fields: &[],
            methods: &[],
            hidden_fields: &[],
            omitted_methods: &[],
            staged_methods: &[],
        }
    }

    fn write_narrow_root<'a>(
        member: Option<NarrowMemberUnit<'a>>,
        this_class: &'a JvmString,
        method: Option<&'a str>,
        siblings: &'a [NestedClassSourceText],
        execution: &'a ExecutionReport,
        header_origin: bool,
        recorded: &mut Vec<RootBodyPosition>,
    ) -> Option<WrittenRoot> {
        let methods: Vec<_> = method
            .into_iter()
            .map(|text| (1, SlotDisposition::PhysicalBaseline(text)))
            .collect();
        let origins =
            header_origin.then(|| (MemberFamilyDerivedKind::HiddenOuterSuperBridge, Vec::new()));
        write_root_class(
            RootClassUnit {
                header: RootClassHeader {
                    this_class,
                    name: "Root",
                    declaration: "class Root",
                    annotation_uses: &[],
                    annotation_refusals: &[],
                    generic_signature: None,
                    generic_refusal: None,
                },
                body_markers: &[],
                enum_projection: None,
                member_table: None,
                declared_methods: u64::from(method.is_some()),
                presented_methods: u64::from(method.is_some()),
                execution,
                member,
                nested_classes: RootNestedDeclarations::Siblings(siblings),
            },
            origins.into_iter(),
            std::iter::empty(),
            methods.into_iter(),
            |position| recorded.push(position),
        )
    }

    #[test]
    fn unspellable_narrow_member_publishes_no_root_text_or_derived_record() {
        let this_class = JvmString::from_unicode("demo/Root");
        let child_name = JvmString::from_unicode("demo/Outer$Child");
        let super_class = JvmString::from_unicode("java/lang/Object");
        let child = definition("child");
        let root = definition("root");
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        let mut recorded = Vec::new();
        let rendered = write_narrow_root(
            Some(narrow_member(
                "not-a-name",
                &child_name,
                Some(&super_class),
                &child,
                &root,
            )),
            &this_class,
            Some("void 😀() {}"),
            &[],
            &execution,
            true,
            &mut recorded,
        );
        assert!(rendered.is_none());
        assert!(recorded.is_empty());
    }

    #[test]
    fn narrow_member_is_appended_once_on_the_final_root_text() {
        let this_class = JvmString::from_unicode("demo/Root");
        let child_name = JvmString::from_unicode("demo/Outer$子");
        let super_class = JvmString::from_unicode("java/lang/Object");
        let child = definition("child");
        let root = definition("root");
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        let member = narrow_member("子", &child_name, Some(&super_class), &child, &root);
        let NestedClassSourceText {
            text: child_text,
            derived: child_derived,
        } = render_narrow_member_unit(member).expect("the minimal member header spells");
        let sibling = nested_child("class 二 {\n    void b() {}\n}\n", "void b");
        let siblings = [sibling];
        for method in [None, Some("void 😀() {}")] {
            let mut recorded = Vec::new();
            let WrittenRoot {
                text: out,
                nested_group: group,
                map,
                ..
            } = write_narrow_root(
                Some(member),
                &this_class,
                method,
                &siblings,
                &execution,
                false,
                &mut recorded,
            )
            .expect("a spellable member renders");
            let mut bare_recorded = Vec::new();
            let WrittenRoot {
                text: bare,
                nested_group: bare_group,
                ..
            } = write_narrow_root(
                None,
                &this_class,
                method,
                &[],
                &execution,
                false,
                &mut bare_recorded,
            )
            .expect("the root without a member renders");
            assert_eq!(bare_group.start, bare.len() - "}\n".len());
            let prefix = &bare[..bare_group.start];
            let mut expected_derived = Vec::new();
            let (expected, expected_group) = finish_root_class(
                prefix.to_owned(),
                method.is_some(),
                Some(NestedClassSourceText {
                    text: child_text.clone(),
                    derived: child_derived.clone(),
                }),
                RenderedNestedDeclarations::Siblings(&siblings),
                &mut expected_derived,
            );
            let derived = map.records();
            assert_eq!(out, expected, "method {method:?}");
            assert_eq!(group, expected_group);
            assert_eq!(derived, expected_derived.as_slice());
            assert!(
                derived
                    .iter()
                    .all(|record| out.get(record.start..record.end).is_some())
            );
            assert_eq!(out.matches(child_text.as_str()).count(), 1);
            assert!(
                recorded
                    .iter()
                    .any(|position| matches!(position, RootBodyPosition::BeforeMethods(_)))
            );
            if let Some(text) = method {
                assert!(recorded.iter().any(|position| {
                    matches!(position, RootBodyPosition::Method { index: 1, range } if out.get(range.clone()) == Some(text))
                }));
            }
            let local = &child_derived[0];
            let placed = &derived[0];
            assert_ne!(placed.start, local.start);
            assert_eq!(
                out.get(placed.start..placed.end),
                child_text.get(local.start..local.end)
            );
            assert!(group.contains(&placed.start) && placed.end <= group.end);
        }
    }

    fn folded_member<'a>(
        simple_name: &'a str,
        this_class: &'a JvmString,
        super_class: Option<&'a JvmString>,
        child: &'a PhysicalDefinitionId,
        root: &'a PhysicalDefinitionId,
    ) -> FoldedMemberUnit<'a> {
        const ACC_PUBLIC: u16 = 0x0001;
        const ACC_STATIC: u16 = 0x0008;
        const ACC_SUPER: u16 = 0x0020;
        FoldedMemberUnit {
            simple_name,
            access_flags: ACC_PUBLIC | ACC_STATIC,
            non_sealed: false,
            header_facts: NarrowMemberHeaderFacts {
                this_class,
                flags: ACC_PUBLIC | ACC_STATIC | ACC_SUPER,
                super_class,
                interfaces: &[],
            },
            generic_type_parameters: None,
            old_name: "Outer$Child",
            annotation_uses: &[],
            annotation_refusals: &[],
            child,
            root,
            fields: &[],
            field_texts: &[],
            methods: &[],
            method_texts: &[],
            fold_targets: &[],
            capture_field_index: None,
            omitted_methods: &[],
            retained_markers: &[],
            retained_member_texts: &[],
            hidden_fields: &[],
            folded_record: None,
        }
    }

    #[test]
    fn static_constructor_rename_shifts_a_body_range_without_a_capture() {
        let this_class = JvmString::from_unicode("demo/Outer$Alpha");
        let super_class = JvmString::from_unicode("java/lang/Object");
        let child = definition("child");
        let root = definition("root");
        let old_name = "Outer$Alpha";
        let simple_name = "Alpha";
        let type_name = "Beta";
        let source = format!("    {old_name}() {{\n    {type_name} value;\n}}");
        let type_at = source.find(type_name).expect("the body names Beta");
        let method = PhysicalMethodId {
            owner: child.clone(),
            name: JvmBytes(b"<init>".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        let derived = [MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::StaticMemberTypeReference,
            start: type_at,
            end: type_at + type_name.len(),
            anchors: Vec::new(),
        }];
        let declaration = MethodDeclaration {
            text: &source,
            derived: &derived,
        };
        let rows = [NarrowMemberMethod {
            index: 0,
            identity: &method,
            text: source.as_str(),
        }];
        let staged = [NarrowMemberStagedMethod {
            index: 0,
            declaration,
        }];
        const ACC_SUPER: u16 = 0x0020;
        let written = render_folded_member_unit(FoldedMemberUnit {
            simple_name,
            access_flags: ACC_PUBLIC | ACC_STATIC,
            non_sealed: false,
            header_facts: crate::class_unit::model::NarrowMemberHeaderFacts {
                this_class: &this_class,
                flags: ACC_PUBLIC | ACC_STATIC | ACC_SUPER,
                super_class: Some(&super_class),
                interfaces: &[],
            },
            generic_type_parameters: None,
            old_name,
            annotation_uses: &[],
            annotation_refusals: &[],
            child: &child,
            root: &root,
            fields: &[],
            field_texts: &[],
            methods: &rows,
            method_texts: &staged,
            fold_targets: &[],
            capture_field_index: None,
            omitted_methods: &[],
            retained_markers: &[],
            retained_member_texts: &[],
            hidden_fields: &[],
            folded_record: None,
        })
        .expect("the static constructor folds");
        let body = written
            .derived
            .iter()
            .find(|entry| entry.kind == MemberFamilyDerivedKind::StaticMemberTypeReference)
            .expect("the type range is kept");
        assert_eq!(
            written.text.get(body.start..body.end),
            Some(type_name),
            "the rename delta must not eat the bytes after Beta"
        );
        let constructor = written
            .derived
            .iter()
            .find(|entry| entry.kind == MemberFamilyDerivedKind::MemberConstructorName)
            .expect("the constructor name is recorded");
        assert_eq!(
            written.text.get(constructor.start..constructor.end),
            Some(simple_name)
        );
    }

    fn spell_folded(member: FoldedMemberUnit<'_>) -> Option<NestedClassSourceText> {
        render_folded_member_unit(member)
    }

    fn write_folded_root<'a>(
        folded: &'a [FoldedMemberUnit<'a>],
        this_class: &'a JvmString,
        method: Option<&'a str>,
        execution: &'a ExecutionReport,
        header_origin: bool,
        recorded: &mut Vec<RootBodyPosition>,
    ) -> Option<WrittenRoot> {
        let methods: Vec<_> = method
            .into_iter()
            .map(|text| (1, SlotDisposition::PhysicalBaseline(text)))
            .collect();
        let origins =
            header_origin.then(|| (MemberFamilyDerivedKind::HiddenOuterSuperBridge, Vec::new()));
        write_root_class(
            RootClassUnit {
                header: RootClassHeader {
                    this_class,
                    name: "Root",
                    declaration: "class Root",
                    annotation_uses: &[],
                    annotation_refusals: &[],
                    generic_signature: None,
                    generic_refusal: None,
                },
                body_markers: &[],
                enum_projection: None,
                member_table: None,
                declared_methods: u64::from(method.is_some()),
                presented_methods: u64::from(method.is_some()),
                execution,
                member: None,
                nested_classes: RootNestedDeclarations::FoldedSiblings(folded),
            },
            origins.into_iter(),
            std::iter::empty(),
            methods.into_iter(),
            |position| recorded.push(position),
        )
    }

    #[test]
    fn unspellable_folded_member_publishes_no_root_text_or_derived_record() {
        let this_class = JvmString::from_unicode("demo/Root");
        let child_name = JvmString::from_unicode("demo/Outer$Child");
        let super_class = JvmString::from_unicode("java/lang/Object");
        let child = definition("child");
        let root = definition("root");
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        let unspellable =
            folded_member("not-a-name", &child_name, Some(&super_class), &child, &root);
        let spellable = folded_member("𐐀", &child_name, Some(&super_class), &child, &root);
        assert!(spell_folded(unspellable).is_none());
        assert!(spell_folded(spellable).is_some());
        let folded = [unspellable, spellable];
        let mut recorded = Vec::new();
        let rendered = write_folded_root(
            &folded,
            &this_class,
            Some("void 😀() {}"),
            &execution,
            true,
            &mut recorded,
        );
        assert!(rendered.is_none());
        assert!(recorded.is_empty());
    }

    #[test]
    fn folded_member_is_appended_once_on_the_final_root_text() {
        let this_class = JvmString::from_unicode("demo/Root");
        let child_name = JvmString::from_unicode("demo/Outer$𐐀");
        let super_class = JvmString::from_unicode("java/lang/Object");
        let child = definition("child");
        let root = definition("root");
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        let member = folded_member("𐐀", &child_name, Some(&super_class), &child, &root);
        let sibling = folded_member("Sibling", &child_name, Some(&super_class), &child, &root);
        let folded = [member, sibling];
        let spelled = folded
            .iter()
            .map(|unit| spell_folded(*unit).expect("the minimal folded header spells"))
            .collect::<Vec<_>>();
        for method in [None, Some("void 😀() {}")] {
            let mut recorded = Vec::new();
            let WrittenRoot {
                text: out,
                nested_group: group,
                map,
                ..
            } = write_folded_root(
                &folded,
                &this_class,
                method,
                &execution,
                false,
                &mut recorded,
            )
            .expect("spellable folded siblings render");
            let mut bare_recorded = Vec::new();
            let WrittenRoot {
                text: bare,
                nested_group: bare_group,
                ..
            } = write_folded_root(
                &[],
                &this_class,
                method,
                &execution,
                false,
                &mut bare_recorded,
            )
            .expect("the root without a folded sibling renders");
            assert_eq!(bare_group.start, bare.len() - "}\n".len());
            let prefix = &bare[..bare_group.start];
            let mut expected_derived = Vec::new();
            let (expected, expected_group) = finish_root_class(
                prefix.to_owned(),
                method.is_some(),
                None,
                RenderedNestedDeclarations::Siblings(&spelled),
                &mut expected_derived,
            );
            let derived = map.records();
            assert_eq!(out, expected, "method {method:?}");
            assert_eq!(group, expected_group);
            assert_eq!(derived, expected_derived.as_slice());
            assert!(
                derived
                    .iter()
                    .all(|record| out.get(record.start..record.end).is_some())
            );
            assert_eq!(out.matches(spelled[0].text.as_str()).count(), 1);
            assert!(out.contains('𐐀'));
            let mut cursor = 0;
            for child in &spelled {
                for local in &child.derived {
                    let placed = &derived[cursor];
                    cursor += 1;
                    assert_eq!(
                        out.get(placed.start..placed.end),
                        child.text.get(local.start..local.end)
                    );
                    assert!(group.contains(&placed.start) && placed.end <= group.end);
                }
            }
            assert_eq!(cursor, derived.len());
            if method.is_some() {
                assert!(recorded.iter().any(|position| {
                    matches!(position, RootBodyPosition::Method { index: 1, .. })
                }));
            } else {
                assert!(
                    recorded
                        .iter()
                        .all(|position| { matches!(position, RootBodyPosition::BeforeMethods(_)) })
                );
            }
        }
    }

    fn enum_projection() -> ClassSourceEnumProjectionTexts {
        ClassSourceEnumProjectionTexts {
            constant_field_indices: Vec::new(),
            backing_field_index: 0,
            implicit_method_indices: Vec::new(),
            constants_text: String::new(),
            constructor_texts: Vec::new(),
            initializer_text: None,
            folded_subclasses: Vec::new(),
        }
    }

    fn nested_enum<'a>(
        simple_name: &'a str,
        this_class: &'a JvmString,
        projection: &'a ClassSourceEnumProjectionTexts,
        anchors: &'a [MemberFamilyPhysicalAnchor],
        descendant: Option<&'a NestedEnumUnit<'a>>,
    ) -> NestedEnumUnit<'a> {
        const ACC_PUBLIC: u16 = 0x0001;
        const ACC_STATIC: u16 = 0x0008;
        const ACC_ENUM: u16 = 0x4000;
        const ACC_SUPER: u16 = 0x0020;
        NestedEnumUnit {
            simple_name,
            access_flags: ACC_PUBLIC | ACC_STATIC,
            header_facts: NarrowMemberHeaderFacts {
                this_class,
                flags: ACC_PUBLIC | ACC_ENUM | ACC_SUPER,
                super_class: None,
                interfaces: &[],
            },
            projection,
            fields: &[],
            methods: &[],
            staged_methods: &[],
            descendant,
            anchors,
        }
    }

    #[test]
    fn unspellable_nested_enum_descendant_publishes_no_outer_text() {
        let this_class = JvmString::from_unicode("demo/Outer$Child");
        let projection = enum_projection();
        let child = nested_enum("not-a-name", &this_class, &projection, &[], None);
        let parent = nested_enum("Outer", &this_class, &projection, &[], Some(&child));
        assert!(write_nested_enum(&child).is_none());
        assert!(
            write_nested_enum(&nested_enum("Outer", &this_class, &projection, &[], None)).is_some()
        );
        assert!(write_nested_enum(&parent).is_none());
    }

    #[test]
    fn nested_enum_descendant_matches_spelling_it_then_appending() {
        let this_class = JvmString::from_unicode("demo/Outer$𐐀");
        let projection = enum_projection();
        let child_anchor = MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: definition("inner"),
        };
        let parent_anchor = MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: definition("outer"),
        };
        let child_anchors = [child_anchor];
        let parent_anchors = [parent_anchor];
        let child = nested_enum("Inner", &this_class, &projection, &child_anchors, None);
        let parent = nested_enum("𐐀", &this_class, &projection, &parent_anchors, Some(&child));
        let child_text = write_nested_enum(&child).expect("the minimal descendant spells");
        let expected =
            spell_nested_enum(&parent, Some(&child_text)).expect("the old append spells");
        let actual = write_nested_enum(&parent).expect("the nested unit spells");
        assert_eq!(actual.text, expected.text);
        assert_eq!(actual.derived, expected.derived);
        assert!(actual.text.contains('𐐀'));
        assert_eq!(actual.text.matches("enum Inner").count(), 1);
    }

    fn annotation_unit<'a>(
        simple_name: &'a str,
        this_class: &'a JvmString,
        interfaces: &'a [JvmString],
        method_text: &'a str,
        owner: &'a PhysicalDefinitionId,
        child: &'a PhysicalDefinitionId,
    ) -> NestedAnnotationUnit<'a> {
        const ACC_PUBLIC: u16 = 0x0001;
        const ACC_STATIC: u16 = 0x0008;
        const ACC_INTERFACE: u16 = 0x0200;
        const ACC_ABSTRACT: u16 = 0x0400;
        const ACC_ANNOTATION: u16 = 0x2000;
        NestedAnnotationUnit {
            simple_name,
            access_flags: ACC_PUBLIC | ACC_STATIC,
            header_facts: NarrowMemberHeaderFacts {
                this_class,
                flags: ACC_PUBLIC | ACC_INTERFACE | ACC_ABSTRACT | ACC_ANNOTATION,
                super_class: None,
                interfaces,
            },
            method_text,
            owner,
            child,
        }
    }

    #[test]
    fn unspellable_nested_annotation_publishes_nothing() {
        let this_class = JvmString::from_unicode("demo/Outer$Child");
        let owner = definition("owner");
        let child = definition("child");
        let unit = annotation_unit(
            "not-a-name",
            &this_class,
            &[],
            "    float value() default 1.0f;",
            &owner,
            &child,
        );
        assert!(write_nested_annotation(&unit, false).is_none());
        assert!(write_nested_annotation(&unit, true).is_none());
    }

    #[test]
    fn nested_annotation_matches_spelling_the_header_then_appending() {
        let this_class = JvmString::from_unicode("demo/Outer$𐐀");
        let annotation = JvmString::from_unicode("java/lang/annotation/Annotation");
        let interfaces = [annotation];
        let owner = definition("owner");
        let child = definition("child");
        let method_text = "    // 元素\n    float value() default 1.0f;";
        let unit = annotation_unit("𐐀", &this_class, &interfaces, method_text, &owner, &child);
        let facts = unit.header_facts;
        let header = crate::source_proof::nested_annotation_header(
            unit.simple_name,
            unit.access_flags,
            (
                facts.this_class,
                facts.flags,
                facts.super_class,
                facts.interfaces,
            ),
        )
        .expect("the non-BMP annotation name spells");
        for has_body_item in [false, true] {
            let mut expected = String::new();
            let mut expected_derived = Vec::new();
            append_nested_annotation(
                &mut expected,
                has_body_item,
                &header,
                unit.method_text,
                unit.owner,
                unit.child,
                &mut expected_derived,
            );
            let (text, derived) = write_nested_annotation(&unit, has_body_item)
                .expect("the nested annotation unit spells");
            assert_eq!(text, expected, "has_body_item {has_body_item}");
            assert_eq!(derived, expected_derived);
            assert!(text.contains('𐐀'));
            let entry = &derived[0];
            assert_eq!(
                entry.kind,
                MemberFamilyDerivedKind::NestedAnnotationDeclaration
            );
            let span = text
                .get(entry.start..entry.end)
                .expect("the span is in the text");
            assert!(
                span.starts_with(&format!("    {header} {{")),
                "the span opens on the declaration"
            );
            assert!(span.ends_with('}'), "the closing brace is inside the span");
            assert!(
                !span.ends_with('\n'),
                "the final newline is outside the span"
            );
            assert_eq!(&text[entry.end..], "\n");
            assert_eq!(
                entry.anchors,
                [
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: owner.clone(),
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ]
            );
        }
    }

    #[test]
    fn write_root_class_budgeted_charges_exact_single_pass_output_bytes_and_rolls_back_on_stop() {
        use jarde_reader::budget::{BudgetDimension, CancellationToken, Limits, UsageSnapshot};

        let this_class = JvmString::from_unicode("p/Host\u{10400}");
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        let make_unit = || RootClassUnit {
            header: RootClassHeader {
                this_class: &this_class,
                name: "Host\u{10400}",
                declaration: "public class Host\u{10400}",
                annotation_uses: &[],
                annotation_refusals: &[],
                generic_signature: None,
                generic_refusal: None,
            },
            body_markers: &[],
            enum_projection: None,
            member_table: None,
            declared_methods: 1,
            presented_methods: 1,
            execution: &execution,
            member: None,
            nested_classes: RootNestedDeclarations::Siblings(&[]),
        };
        let method_text = "    static String greet() {\n        return \"中文\u{10400}\";\n    }\n";

        // 1. Generous budget: OutputBytes charged == written.text.len() == written.written_bytes.
        let mut full_budget = Budget::new(Limits {
            output_bytes: 1 << 16,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        let mut recorded_positions = Vec::new();
        let written = write_root_class_budgeted(
            make_unit(),
            std::iter::empty(),
            std::iter::empty(),
            std::iter::once((0u64, SlotDisposition::PhysicalBaseline(method_text))),
            &mut full_budget,
            |pos| recorded_positions.push(pos),
        )
        .expect("generous budget succeeds");
        let exact_bytes = written.text.len() as u64;
        assert_eq!(written.written_bytes, exact_bytes);
        assert_eq!(full_budget.usage().output_bytes, exact_bytes);
        assert_eq!(
            &written.text[written.header_range.clone()],
            "public class Host\u{10400} {"
        );
        assert!(recorded_positions.iter().any(|pos| matches!(
            pos,
            RootBodyPosition::Method { index: 0, range }
                if written.text.get(range.clone()) == Some(method_text)
        )));

        // 2. Exact OutputBytes limit succeeds byte-for-byte identically.
        let mut exact_budget = Budget::new(Limits {
            output_bytes: exact_bytes,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        let exact = write_root_class_budgeted(
            make_unit(),
            std::iter::empty(),
            std::iter::empty(),
            std::iter::once((0u64, SlotDisposition::PhysicalBaseline(method_text))),
            &mut exact_budget,
            |_| {},
        )
        .expect("exact output bytes succeeds");
        assert_eq!(exact.text, written.text);
        assert_eq!(exact_budget.usage().output_bytes, exact_bytes);

        // 3. One byte short stops cleanly and never invokes `record`.
        let mut short_budget = Budget::new(Limits {
            output_bytes: exact_bytes - 1,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        let mut short_records = 0usize;
        let err = write_root_class_budgeted(
            make_unit(),
            std::iter::empty(),
            std::iter::empty(),
            std::iter::once((0u64, SlotDisposition::PhysicalBaseline(method_text))),
            &mut short_budget,
            |_| short_records += 1,
        )
        .err()
        .expect("one byte short must fail");
        assert!(matches!(
            err,
            ClassWriteError::Stopped(ReaderError::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes,
                ..
            })
        ));
        assert_eq!(short_records, 0);
        assert!(short_budget.usage().output_bytes < exact_bytes);

        // 4. Cancelled token stops before charging any byte and never invokes `record`.
        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled_budget = Budget::with_cancellation_token(
            Limits {
                output_bytes: 1 << 16,
                elapsed_millis: u64::MAX,
                ..Limits::default()
            },
            token,
        );
        let mut cancelled_records = 0usize;
        let err = write_root_class_budgeted(
            make_unit(),
            std::iter::empty(),
            std::iter::empty(),
            std::iter::once((0u64, SlotDisposition::PhysicalBaseline(method_text))),
            &mut cancelled_budget,
            |_| cancelled_records += 1,
        )
        .err()
        .expect("cancelled token must fail");
        assert!(matches!(
            err,
            ClassWriteError::Stopped(ReaderError::Cancelled { .. })
        ));
        assert_eq!(cancelled_records, 0);
        assert_eq!(cancelled_budget.usage().output_bytes, 0);
    }

    #[test]
    fn write_proved_record_emits_the_regenerated_header_and_stops_atomically() {
        use crate::ast::Type;
        use crate::class_unit::channels::record_unit::{
            ProvedRecordComponent, RecordCanonicalConstructor, RecordNesting,
            RecordObjectMethodSlots,
        };
        use jarde_reader::budget::{BudgetDimension, Limits};

        let this_class = JvmString::from_unicode("p/Counter");
        let header = || RootClassHeader {
            this_class: &this_class,
            name: "Counter",
            // The physical declaration is not what a record unit writes.
            declaration: "public final class Counter",
            annotation_uses: &[],
            annotation_refusals: &[],
            generic_signature: None,
            generic_refusal: None,
        };
        let proved = ProvedRecord {
            access_flags: crate::facts::ACC_PUBLIC,
            simple_name: "Counter".to_owned(),
            nesting: RecordNesting::TopLevel,
            interfaces: Vec::new(),
            components: vec![
                ProvedRecordComponent {
                    name: "count".to_owned(),
                    ty: Type::Int,
                },
                ProvedRecordComponent {
                    name: "elapsed".to_owned(),
                    ty: Type::Long,
                },
            ],
            canonical_constructor: RecordCanonicalConstructor::Generated(1),
            field_indices: vec![0, 1],
            accessor_indices: vec![2, 3],
            object_methods: RecordObjectMethodSlots {
                equals_index: 4,
                hash_code_index: 5,
                to_string_index: 6,
            },
        };
        let execution = ExecutionReport::Complete {
            usage: UsageSnapshot::default(),
        };
        let limits = |output_bytes: u64| {
            Budget::new(Limits {
                output_bytes,
                elapsed_millis: u64::MAX,
                ..Limits::default()
            })
        };

        let mut full = limits(1 << 16);
        let written = write_proved_record(header(), &proved, &execution, &mut full).unwrap();
        assert_eq!(
            &written.text[written.header_range.clone()],
            "public record Counter(int count, long elapsed) {"
        );
        assert!(written.text.contains("package p;\n\n"));
        assert!(written.text.ends_with("}\n"));
        // No physical member is walked: the body is empty and no derived record is bound.
        assert_eq!(&written.text[written.header_range.end..], "\n}\n");
        assert_eq!(
            written.nested_group,
            written.text.len() - 2..written.text.len() - 2
        );
        assert!(written.map.records().is_empty(), "{:?}", written.map);
        assert_eq!(written.written_bytes, written.text.len() as u64);
        assert_eq!(full.usage().output_bytes, written.written_bytes);

        let exact_bytes = written.written_bytes;
        let mut exact = limits(exact_bytes);
        let again = write_proved_record(header(), &proved, &execution, &mut exact).unwrap();
        assert_eq!(again.text, written.text);
        assert_eq!(again.header_range, written.header_range);

        let mut short = limits(exact_bytes - 1);
        let err = write_proved_record(header(), &proved, &execution, &mut short)
            .err()
            .unwrap();
        assert!(matches!(
            err,
            ClassWriteError::Stopped(ReaderError::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes,
                ..
            })
        ));

        // A default-package record writes no `package` line.
        let plain = JvmString::from_unicode("Dot");
        let written = write_proved_record(
            RootClassHeader {
                this_class: &plain,
                name: "Dot",
                declaration: "x",
                annotation_uses: &[],
                annotation_refusals: &[],
                generic_signature: None,
                generic_refusal: None,
            },
            &ProvedRecord {
                simple_name: "Dot".to_owned(),
                components: Vec::new(),
                ..proved
            },
            &execution,
            &mut limits(1 << 16),
        )
        .unwrap();
        assert_eq!(
            &written.text[written.header_range.clone()],
            "public record Dot() {"
        );
        assert!(!written.text.contains("package "));
    }

    #[test]
    fn render_folded_nested_record_covers_visibilities_implements_empty_and_custom_ctor() {
        use crate::ast::Type;
        use crate::class_unit::channels::record_unit::{
            ProvedRecordComponent, RecordConstructorVisibility, RecordObjectMethodSlots,
        };
        use crate::class_unit::model::{
            FoldedRecordCustomConstructor, FoldedRecordUnit, NarrowMemberField, NarrowMemberMethod,
        };
        use jarde_reader::model::{JvmBytes, MemberKey, PhysicalMemberId, PhysicalMethodId};

        let root = definition("root");
        let child = definition("child");
        let super_class = JvmString::from_unicode("java/lang/Record");
        const ACC_SUPER: u16 = 0x0020;

        let make_field = |name: &[u8], desc: &[u8]| PhysicalMemberId {
            owner: child.clone(),
            member: MemberKey::Field {
                name: JvmBytes(name.to_vec()),
                descriptor: JvmBytes(desc.to_vec()),
            },
        };
        let make_method = |name: &[u8], desc: &[u8]| PhysicalMethodId {
            owner: child.clone(),
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(desc.to_vec()),
        };

        // 1. All 4 visibilities omit redundant `static`/`final` and apply `fold_targets` to
        //    components (including arrays) and `implements`, while omitting generated fields and
        //    methods WITHOUT emitting `HiddenAssertSwitchField`.
        for (vis_flag, member_flags, class_flags, expected_prefix) in [
            (
                ACC_PUBLIC,
                ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
                ACC_PUBLIC | ACC_FINAL | ACC_SUPER,
                "public record ",
            ),
            (
                ACC_PROTECTED,
                ACC_PROTECTED | ACC_STATIC | ACC_FINAL,
                ACC_PUBLIC | ACC_FINAL | ACC_SUPER,
                "protected record ",
            ),
            (0, ACC_STATIC | ACC_FINAL, ACC_FINAL | ACC_SUPER, "record "),
            (
                ACC_PRIVATE,
                ACC_PRIVATE | ACC_STATIC | ACC_FINAL,
                ACC_FINAL | ACC_SUPER,
                "private record ",
            ),
        ] {
            let this_class = JvmString::from_unicode("p/Outer$Box");
            let fld_p = make_field(b"p", b"Lp/Outer$Pair;");
            let fld_arr = make_field(b"items", b"[Lp/Outer$Pair;");
            let fld_static = make_field(b"count", b"I");
            let fields = [
                NarrowMemberField {
                    index: 0,
                    identity: &fld_p,
                    annotations: &[],
                    declaration: Some("private final p.Outer$Pair p"),
                    markers: &[],
                },
                NarrowMemberField {
                    index: 1,
                    identity: &fld_arr,
                    annotations: &[],
                    declaration: Some("private final p.Outer$Pair[] items"),
                    markers: &[],
                },
                NarrowMemberField {
                    index: 2,
                    identity: &fld_static,
                    annotations: &[],
                    declaration: Some("public static int count"),
                    markers: &[],
                },
            ];
            let m_ctor = make_method(b"<init>", b"(Lp/Outer$Pair;[Lp/Outer$Pair;)V");
            let m_p = make_method(b"p", b"()Lp/Outer$Pair;");
            let m_items = make_method(b"items", b"()[Lp/Outer$Pair;");
            let m_eq = make_method(b"equals", b"(Ljava/lang/Object;)Z");
            let m_hc = make_method(b"hashCode", b"()I");
            let m_ts = make_method(b"toString", b"()Ljava/lang/String;");
            let m_extra = make_method(b"tag", b"()I");
            let methods = [
                NarrowMemberMethod {
                    index: 0,
                    identity: &m_ctor,
                    text: "    public Outer$Box(p.Outer$Pair p, p.Outer$Pair[] items) {\n        super();\n    }\n",
                },
                NarrowMemberMethod {
                    index: 1,
                    identity: &m_p,
                    text: "    public p.Outer$Pair p() {\n        return this.p;\n    }\n",
                },
                NarrowMemberMethod {
                    index: 2,
                    identity: &m_items,
                    text: "    public p.Outer$Pair[] items() {\n        return this.items;\n    }\n",
                },
                NarrowMemberMethod {
                    index: 3,
                    identity: &m_eq,
                    text: "    public final boolean equals(java.lang.Object o) {\n        return false;\n    }\n",
                },
                NarrowMemberMethod {
                    index: 4,
                    identity: &m_hc,
                    text: "    public final int hashCode() {\n        return 0;\n    }\n",
                },
                NarrowMemberMethod {
                    index: 5,
                    identity: &m_ts,
                    text: "    public final java.lang.String toString() {\n        return \"\";\n    }\n",
                },
                NarrowMemberMethod {
                    index: 6,
                    identity: &m_extra,
                    text: "    public int tag() {\n        return 42;\n    }\n",
                },
            ];
            let record = FoldedRecordUnit {
                proved: ProvedRecord {
                    access_flags: vis_flag,
                    simple_name: "Box".to_owned(),
                    nesting: RecordNesting::StaticMember {
                        outer_class: JvmBytes(b"p/Outer".to_vec()),
                        simple_name: "Box".to_owned(),
                        nest_host: JvmBytes(b"p/Outer".to_vec()),
                        member_access_flags: member_flags,
                    },
                    interfaces: vec!["p.Outer$Tag".to_owned(), "java.io.Serializable".to_owned()],
                    components: vec![
                        ProvedRecordComponent {
                            name: "p".to_owned(),
                            ty: Type::Reference("p.Outer$Pair".to_owned()),
                        },
                        ProvedRecordComponent {
                            name: "items".to_owned(),
                            ty: Type::Reference("p.Outer$Pair[]".to_owned()),
                        },
                    ],
                    canonical_constructor: RecordCanonicalConstructor::Generated(0),
                    field_indices: vec![0, 1],
                    accessor_indices: vec![1, 2],
                    object_methods: RecordObjectMethodSlots {
                        equals_index: 3,
                        hash_code_index: 4,
                        to_string_index: 5,
                    },
                },
                custom_constructor: None,
            };
            let written = render_folded_member_unit(FoldedMemberUnit {
                simple_name: "Box",
                access_flags: member_flags,
                non_sealed: false,
                header_facts: NarrowMemberHeaderFacts {
                    this_class: &this_class,
                    flags: class_flags,
                    super_class: Some(&super_class),
                    interfaces: &[],
                },
                generic_type_parameters: None,
                old_name: "Outer$Box",
                annotation_uses: &[],
                annotation_refusals: &[],
                child: &child,
                root: &root,
                fields: &fields,
                field_texts: &[],
                methods: &methods,
                method_texts: &[],
                fold_targets: &[("p.Outer$Pair", "Pair"), ("p.Outer$Tag", "Tag")],
                capture_field_index: None,
                omitted_methods: &[],
                retained_markers: &[],
                retained_member_texts: &[],
                hidden_fields: &[],
                folded_record: Some(&record),
            })
            .expect("folded record renders");
            let expected_header = format!(
                "{expected_prefix}Box(Pair p, Pair[] items) implements Tag, java.io.Serializable {{"
            );
            assert!(
                written
                    .text
                    .starts_with(&format!("    {expected_header}\n")),
                "header mismatch:\n{}",
                written.text
            );
            assert!(!written.text.contains("static record"));
            assert!(!written.text.contains("final record"));
            assert!(!written.text.contains("private final p.Outer$Pair"));
            assert!(!written.text.contains("equals("));
            assert!(!written.text.contains("hashCode("));
            assert!(!written.text.contains("toString("));
            assert!(written.text.contains("        public static int count;\n"));
            assert!(written.text.contains("        public int tag() {\n"));
            assert!(
                !written
                    .derived
                    .iter()
                    .any(|d| d.kind == MemberFamilyDerivedKind::HiddenAssertSwitchField),
                "component fields must not pollute HiddenAssertSwitchField: {:?}",
                written.derived
            );
            let decl_origin = written
                .derived
                .iter()
                .find(|d| d.kind == MemberFamilyDerivedKind::MemberClassDeclaration)
                .expect("header origin");
            assert_eq!(
                written.text.get(decl_origin.start..decl_origin.end),
                Some(expected_header.as_str())
            );
        }

        // 2. 0-component nested record.
        let empty_class = JvmString::from_unicode("p/Outer$Empty");
        let empty_record = FoldedRecordUnit {
            proved: ProvedRecord {
                access_flags: ACC_PUBLIC,
                simple_name: "Empty".to_owned(),
                nesting: RecordNesting::StaticMember {
                    outer_class: JvmBytes(b"p/Outer".to_vec()),
                    simple_name: "Empty".to_owned(),
                    nest_host: JvmBytes(b"p/Outer".to_vec()),
                    member_access_flags: ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
                },
                interfaces: Vec::new(),
                components: Vec::new(),
                canonical_constructor: RecordCanonicalConstructor::Generated(0),
                field_indices: Vec::new(),
                accessor_indices: Vec::new(),
                object_methods: RecordObjectMethodSlots {
                    equals_index: 1,
                    hash_code_index: 2,
                    to_string_index: 3,
                },
            },
            custom_constructor: None,
        };
        let empty_written = render_folded_member_unit(FoldedMemberUnit {
            simple_name: "Empty",
            access_flags: ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
            non_sealed: false,
            header_facts: NarrowMemberHeaderFacts {
                this_class: &empty_class,
                flags: ACC_PUBLIC | ACC_FINAL | ACC_SUPER,
                super_class: Some(&super_class),
                interfaces: &[],
            },
            generic_type_parameters: None,
            old_name: "Outer$Empty",
            annotation_uses: &[],
            annotation_refusals: &[],
            child: &child,
            root: &root,
            fields: &[],
            field_texts: &[],
            methods: &[],
            method_texts: &[],
            fold_targets: &[],
            capture_field_index: None,
            omitted_methods: &[],
            retained_markers: &[],
            retained_member_texts: &[],
            hidden_fields: &[],
            folded_record: Some(&empty_record),
        })
        .expect("0-component nested record renders");
        assert_eq!(empty_written.text, "    public record Empty() {\n    }\n");

        // 3. Custom/compact canonical constructor: renames `Outer$Checked` -> `Checked`, rewrites
        //    folded component parameter types, indents to 8 spaces, and anchors MemberConstructorName.
        let checked_class = JvmString::from_unicode("p/Outer$Checked");
        let m_ctor = make_method(b"<init>", b"(Lp/Outer$Pair;I)V");
        let m_p = make_method(b"p", b"()Lp/Outer$Pair;");
        let m_n = make_method(b"n", b"()I");
        let m_eq = make_method(b"equals", b"(Ljava/lang/Object;)Z");
        let m_hc = make_method(b"hashCode", b"()I");
        let m_ts = make_method(b"toString", b"()Ljava/lang/String;");
        let checked_methods = [
            NarrowMemberMethod {
                index: 0,
                identity: &m_ctor,
                text: "    public Outer$Checked(p.Outer$Pair p, int n) {\n        super();\n    }\n",
            },
            NarrowMemberMethod {
                index: 1,
                identity: &m_p,
                text: "",
            },
            NarrowMemberMethod {
                index: 2,
                identity: &m_n,
                text: "",
            },
            NarrowMemberMethod {
                index: 3,
                identity: &m_eq,
                text: "",
            },
            NarrowMemberMethod {
                index: 4,
                identity: &m_hc,
                text: "",
            },
            NarrowMemberMethod {
                index: 5,
                identity: &m_ts,
                text: "",
            },
        ];
        for custom_text in [
            "    public Outer$Checked(p.Outer$Pair p, int n) {\n        this.p = p;\n        this.n = n;\n    }\n",
            "    public Checked(p.Outer$Pair p, int n) {\n        this.p = p;\n        this.n = n;\n    }\n",
        ] {
            let checked_record = FoldedRecordUnit {
                proved: ProvedRecord {
                    access_flags: ACC_PRIVATE,
                    simple_name: "Checked".to_owned(),
                    nesting: RecordNesting::StaticMember {
                        outer_class: JvmBytes(b"p/Outer".to_vec()),
                        simple_name: "Checked".to_owned(),
                        nest_host: JvmBytes(b"p/Outer".to_vec()),
                        member_access_flags: ACC_PRIVATE | ACC_STATIC | ACC_FINAL,
                    },
                    interfaces: Vec::new(),
                    components: vec![
                        ProvedRecordComponent {
                            name: "p".to_owned(),
                            ty: Type::Reference("p.Outer$Pair".to_owned()),
                        },
                        ProvedRecordComponent {
                            name: "n".to_owned(),
                            ty: Type::Int,
                        },
                    ],
                    canonical_constructor: RecordCanonicalConstructor::Custom {
                        index: 0,
                        visibility: RecordConstructorVisibility::Public,
                    },
                    field_indices: vec![0, 1],
                    accessor_indices: vec![1, 2],
                    object_methods: RecordObjectMethodSlots {
                        equals_index: 3,
                        hash_code_index: 4,
                        to_string_index: 5,
                    },
                },
                custom_constructor: Some(FoldedRecordCustomConstructor {
                    index: 0,
                    text: custom_text.to_owned(),
                    body_start: custom_text.find("{\n").unwrap() + 2,
                    body_end: custom_text.len() - "    }\n".len(),
                    body_segments: Vec::new(),
                }),
            };
            let rendered = render_folded_member_unit(FoldedMemberUnit {
                simple_name: "Checked",
                access_flags: ACC_PRIVATE | ACC_STATIC | ACC_FINAL,
                non_sealed: false,
                header_facts: NarrowMemberHeaderFacts {
                    this_class: &checked_class,
                    flags: ACC_FINAL | ACC_SUPER,
                    super_class: Some(&super_class),
                    interfaces: &[],
                },
                generic_type_parameters: None,
                old_name: "Outer$Checked",
                annotation_uses: &[],
                annotation_refusals: &[],
                child: &child,
                root: &root,
                fields: &[],
                field_texts: &[],
                methods: &checked_methods,
                method_texts: &[],
                fold_targets: &[("p.Outer$Pair", "Pair")],
                capture_field_index: None,
                omitted_methods: &[],
                retained_markers: &[],
                retained_member_texts: &[],
                hidden_fields: &[],
                folded_record: Some(&checked_record),
            })
            .expect("custom ctor nested record renders");
            assert_eq!(
                rendered.text,
                "    private record Checked(Pair p, int n) {\n        public Checked(Pair p, int n) {\n            this.p = p;\n            this.n = n;\n        }\n    }\n"
            );
            let ctor_origin = rendered
                .derived
                .iter()
                .find(|d| d.kind == MemberFamilyDerivedKind::MemberConstructorName)
                .expect("MemberConstructorName derived range");
            assert_eq!(
                rendered.text.get(ctor_origin.start..ctor_origin.end),
                Some("Checked")
            );
        }
    }
}
