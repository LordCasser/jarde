//! The class-level finite modification plan: one ownership ledger over one class's text, the
//! candidate a projection channel proposes against it, and the conflict detector that decides
//! which proposals may commit.
//!
//! # The ledger owns claims; candidates only propose them
//!
//! [`ClassModificationPlan`] records, per committed candidate, exactly what that candidate now
//! owns: which [`Slot`] it wrote, which [`Declaration`] it hid, which markers and origins it
//! produced, and — when it carried text — the exact [`TextRevision`] the class text has after it.
//! A later candidate is checked against those recorded facts alone. [`DeclarationKey`] compares
//! full physical identities, never table indices or names, so two channels that name one physical
//! member collide even when they record different indices for it, and two distinct physical
//! members with identical binary names never merge.
//!
//! # Hides and writes meet at the owner
//!
//! A hide is a claim about a declaration; a write is a claim about one slot of one declaration.
//! Because every slot answers with its owning declaration ([`Slot::owner_key`]), hiding a method
//! conflicts with a committed `MethodBody` write exactly as with a `MethodDeclaration` write, and
//! hiding a child conflicts with any slot owned by that child's definition
//! (`ChildPlacement`, `FieldOrder`, `UnitForm`). The narrow checked compositions
//! ([`CompositionContract`]) are the only way a second candidate may write an already-owned slot,
//! and none of them grants a second hide.
//!
//! # Text placement and derived-range relocation
//!
//! Text-bearing placements are checked against the ledger's bound [`TextRevision`] before any
//! byte is produced: every range must sit in bounds and on UTF-8 character boundaries of the text
//! it names, one candidate's own edits must not overlap (adjacent ranges and endpoint insertions
//! are legal), and every byte a placement keeps must be the base's own. A writer that has already
//! assembled its text states its spans as [`PairedSpan`]s over that text
//! ([`ClassModificationPlan::paired_writer_placement`]): every byte outside them is checked
//! verbatim, and an accepted set is exactly the group of local replacements its spans describe —
//! each span stands for the bytes it names in the assembled text — so the ledger places it by that
//! same composition rather than by a publication path of its own. A writer whose pairs do not
//! check out arrives as [`Placement::Rejected`] instead: it carries the revision it was read at
//! and the diagnostic it was refused with, and places nothing.
//! A single replacement
//! ([`Placement::LocalReplacement`]) states one range of the bound text and its replacement's
//! derived spans in the replacement's own coordinates, validated there before either end is
//! shifted once. A group of local replacements ([`Placement::LocalReplacements`]) states the same
//! per edit, ascending, so one transaction rewrites several nonadjacent ranges and inserts
//! between them while every edit's spans are still validated in its own fragment's coordinates.
//! Such a group also states the spans it carries over bytes it keeps verbatim: those are proven
//! against the bound text, shifted through the group's own edits, and refused unless every byte
//! they name survives whole.
//! An insertion group ([`Placement::OverrideAnnotations`]) states only its ordered
//! insertion points, each one checked as the gap up to it is copied. Derived spans the candidate
//! places land in exact final coordinates, and every derived span a prior commit left behind is
//! relocated through the same applied edits or dropped when the candidate replaced the bytes it
//! was proven against. A method-body origin is also dropped when a zero-width insertion lands
//! strictly inside it: growing that range would name bytes that are not the recovered body.

use std::collections::HashMap;
use std::ops::Range;

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::error::Error as ReaderError;
use jarde_reader::model::{PhysicalDefinitionId, PhysicalMemberId, PhysicalMethodId};

use crate::emit::source_map::ClassSourceMetadataOrigin;
use crate::source_map::{
    MemberFamilyDerivedKind, MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor, OriginSet,
};

/// Which class-level projection channel a candidate speaks for. The set is closed: a channel that
/// is not listed here has no slot vocabulary to claim and cannot commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionKind {
    EnumSwitch,
    ArrayConstructorHelper,
    LambdaCompanion,
    Bridge,
    StaticInitializer,
    InstanceArrayInitializer,
    EnumConstants,
    AssertStatement,
    DeclaredGenericTypes,
    GenericCallComponent,
    PackageInfo,
    ModuleInfo,
    MemberFamily,
    DeclarationPair,
    NestedEnum,
    NestedAnnotation,
    MemberFold,
    DoubleBrace,
    AnonymousInterface,
    AnonymousSuper,
    NestedAnonymousInterface,
    DirectOverride,
    IntegerConstantNames,
    PoolSpelledFallback,
    /// The whole `record` header javac regenerates from proved components; the physical
    /// fields and methods are hidden as the compiler-derived members of that header.
    RecordDeclaration,
    /// The `sealed` header whose `permits` clause every selected physical subclass proved; the
    /// members stay the ordinary write under that header.
    SealedDeclaration,
}

/// One declaration a candidate can hide, named by its full physical identity — never by a table
/// index or a name alone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Declaration {
    Class(PhysicalDefinitionId),
    Field { id: PhysicalMemberId, index: u64 },
    Method { id: PhysicalMethodId, index: u64 },
    Child(PhysicalDefinitionId),
}

impl Declaration {
    /// The canonical key this declaration is owned and compared by: its physical identity, with
    /// the table index the candidate observed left out.
    pub fn key(&self) -> DeclarationKey {
        match self {
            Declaration::Class(definition) => DeclarationKey::Class(definition.clone()),
            Declaration::Field { id, .. } => DeclarationKey::Field(id.clone()),
            Declaration::Method { id, .. } => DeclarationKey::Method(id.clone()),
            Declaration::Child(definition) => DeclarationKey::Child(definition.clone()),
        }
    }
}

/// The canonical identity of one declaration, as the ledger owns it.
///
/// The key compares physical identities only. A table index is a position one candidate observed,
/// not a fact the ledger owns: two claims that name one physical member with different indices are
/// one owner (the discrepancy is detected, not merged past), while distinct physical members with
/// identical names and descriptors never collide. The keys are compared and hashed; the ledger
/// reports conflicts by naming the claims that collided, so it never needs to order them.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum DeclarationKey {
    Class(PhysicalDefinitionId),
    Field(PhysicalMemberId),
    Method(PhysicalMethodId),
    Child(PhysicalDefinitionId),
}

/// One slot of one class's presentation a candidate can write: a claim narrower than the
/// declaration it belongs to, so a channel that only rewrites a body does not fight a channel
/// that only rewrites the declaration above it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Slot {
    ClassHeader(PhysicalDefinitionId),
    FieldDeclaration { id: PhysicalMemberId, index: u64 },
    MethodDeclaration { id: PhysicalMethodId, index: u64 },
    MethodBody { id: PhysicalMethodId, index: u64 },
    ChildPlacement(PhysicalDefinitionId),
    FieldOrder(PhysicalDefinitionId),
    UnitForm(PhysicalDefinitionId),
}

impl Slot {
    /// The ownership key of this slot's place in the text.
    pub fn key(&self) -> SlotKey {
        match self {
            Slot::ClassHeader(definition) => SlotKey::ClassHeader(definition.clone()),
            Slot::FieldDeclaration { id, .. } => SlotKey::FieldDeclaration(id.clone()),
            Slot::MethodDeclaration { id, .. } => SlotKey::MethodDeclaration(id.clone()),
            Slot::MethodBody { id, .. } => SlotKey::MethodBody(id.clone()),
            Slot::ChildPlacement(definition) => SlotKey::ChildPlacement(definition.clone()),
            Slot::FieldOrder(definition) => SlotKey::FieldOrder(definition.clone()),
            Slot::UnitForm(definition) => SlotKey::UnitForm(definition.clone()),
        }
    }

    /// The declaration this slot is a claim about. `ClassHeader` names the class; the
    /// definition-shaped slots of a nested unit (`ChildPlacement`, `FieldOrder`, `UnitForm`)
    /// name the child the unit belongs to — which is what makes hiding that child conflict with
    /// any of them.
    pub fn owner_declaration(&self) -> Declaration {
        match self {
            Slot::ClassHeader(definition) => Declaration::Class(definition.clone()),
            Slot::FieldDeclaration { id, index } => Declaration::Field {
                id: id.clone(),
                index: *index,
            },
            Slot::MethodDeclaration { id, index } => Declaration::Method {
                id: id.clone(),
                index: *index,
            },
            Slot::MethodBody { id, index } => Declaration::Method {
                id: id.clone(),
                index: *index,
            },
            Slot::ChildPlacement(definition)
            | Slot::FieldOrder(definition)
            | Slot::UnitForm(definition) => Declaration::Child(definition.clone()),
        }
    }

    /// The canonical key of [`Slot::owner_declaration`]: what a hide of that declaration is
    /// checked against.
    pub fn owner_key(&self) -> DeclarationKey {
        self.owner_declaration().key()
    }

    /// The physical class definition that owns this slot (used to detect child-scope conflicts
    /// when any header, field, method, or placement slot belongs to a hidden child definition).
    pub fn owner_definition(&self) -> &PhysicalDefinitionId {
        match self {
            Slot::ClassHeader(definition)
            | Slot::ChildPlacement(definition)
            | Slot::FieldOrder(definition)
            | Slot::UnitForm(definition) => definition,
            Slot::FieldDeclaration { id, .. } => &id.owner,
            Slot::MethodDeclaration { id, .. } | Slot::MethodBody { id, .. } => &id.owner,
        }
    }
}

/// The ownership key of one slot: its kind and the physical identity it is a place for, with the
/// observed table index left out — the same identity rule [`DeclarationKey`] states.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum SlotKey {
    ClassHeader(PhysicalDefinitionId),
    FieldDeclaration(PhysicalMemberId),
    MethodDeclaration(PhysicalMethodId),
    MethodBody(PhysicalMethodId),
    ChildPlacement(PhysicalDefinitionId),
    FieldOrder(PhysicalDefinitionId),
    UnitForm(PhysicalDefinitionId),
}

/// How a hidden declaration is presented in the text it vanished from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HiddenRendering {
    /// The declaration's text is simply gone.
    Omitted,
    /// The declaration's place carries a marker comment saying what was hidden and why.
    ProofComment,
}

/// One narrow, checked composition: a second write to a slot an earlier commit already owns,
/// allowed only when the pairing is exact and never as a second hide.
///
/// A contract paired with a slot kind it does not answer for is not an error by itself — the
/// write is then checked as a plain write, and an already-owned slot refuses it with
/// [`Conflict::SameSlotWrite`] like any other.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompositionContract {
    /// Appending a proved initializer onto an exact accepted `FieldDeclaration`.
    FieldInitializerAppend,
    /// Replaying a declared body over the declaration-only `MethodBody` result of a generic
    /// projection channel ([`ProjectionKind::GenericCallComponent`] or
    /// [`ProjectionKind::DeclaredGenericTypes`]). A body written by any other channel states a
    /// different recovery decision, not a declaration-only placeholder, and is never replayed
    /// over.
    DeclaredBodyOverDeclaration,
    /// Re-spelling an exact accepted member emission inside a family fold, on the declaration
    /// slot or the body slot that emission already owns.
    FoldRespellEmission,
    /// A pool-spelled structural fallback replacing the baseline recovery presentation of a unit
    /// or of one method body.
    BaselineFallbackSelection,
    /// Inserting a proved `@Override` ahead of an accepted method declaration. It composes only
    /// over [`SlotKey::MethodDeclaration`] and never bypasses a hide: a hidden target is refused
    /// before any composition is considered.
    OverrideAnnotationPrepend,
}

impl CompositionContract {
    /// Whether this contract may compose over an existing owner of exactly this slot kind,
    /// committed by exactly this channel. The owning channel is part of the contract: the same
    /// slot written by a different channel carries a different recovery decision, which no
    /// composition may overwrite.
    fn composes_over(self, existing: &SlotKey, existing_channel: ProjectionKind) -> bool {
        match self {
            CompositionContract::FieldInitializerAppend => {
                matches!(existing, SlotKey::FieldDeclaration(_))
            }
            CompositionContract::DeclaredBodyOverDeclaration => {
                matches!(existing, SlotKey::MethodBody(_))
                    && matches!(
                        existing_channel,
                        ProjectionKind::GenericCallComponent | ProjectionKind::DeclaredGenericTypes
                    )
            }
            CompositionContract::FoldRespellEmission => matches!(
                existing,
                SlotKey::MethodDeclaration(_) | SlotKey::MethodBody(_)
            ),
            CompositionContract::BaselineFallbackSelection => {
                matches!(existing, SlotKey::UnitForm(_) | SlotKey::MethodBody(_))
            }
            CompositionContract::OverrideAnnotationPrepend => {
                matches!(existing, SlotKey::MethodDeclaration(_))
            }
        }
    }
}

/// One edit a candidate proposes. The payload type is the channel's own — the ledger records the
/// claim, and the adapter installs the accepted payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Edit<P> {
    Write {
        slot: Slot,
        payload: P,
        compose: Option<CompositionContract>,
        origins: Vec<OriginSeed>,
    },
    Hide {
        target: Declaration,
        rendering: HiddenRendering,
        origins: Vec<OriginSeed>,
    },
    Marker {
        line: String,
        origins: Vec<OriginSeed>,
    },
}

/// One piece of evidence a claim was read from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OriginSeed {
    /// One anchor read beside the class file's own metadata.
    Metadata(MemberFamilyPhysicalAnchor),
    /// One bytecode point inside one method body.
    MethodBci { method: PhysicalMethodId, bci: u32 },
    /// The presentation-side origin set one recovered body already carries.
    MethodOriginSet(OriginSet),
    /// One derived span a text placement placed: its kind and physical anchors. The byte range
    /// itself lives in the placement, not here.
    Derived {
        kind: MemberFamilyDerivedKind,
        anchors: Vec<MemberFamilyPhysicalAnchor>,
    },
}

/// Whose uses one candidate's rewrite touches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UseScope {
    CurrentClass(PhysicalDefinitionId),
    SelectedFamily {
        root: PhysicalDefinitionId,
        members: Vec<PhysicalDefinitionId>,
    },
    RequestView,
}

/// What became of one use under the candidate's rewrite.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UseDisposition {
    Rewritten,
    Absorbed,
    VerifiedUnchanged,
}

/// One use site the candidate accounted for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UseSite {
    MethodPoint {
        caller: PhysicalMethodId,
        bci: u32,
        disposition: UseDisposition,
    },
    CreationSite {
        caller: PhysicalMethodId,
        allocation_bci: u32,
        constructor_bci: u32,
        disposition: UseDisposition,
    },
    MetadataRef {
        owner: PhysicalDefinitionId,
        anchor: Box<MemberFamilyPhysicalAnchor>,
        disposition: UseDisposition,
    },
}

/// The candidate's statement about the closure of its affected uses.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RelatedUses {
    /// The rewrite touches no use outside the candidate's own claims.
    NoAffectedUses,
    /// Every affected use within the stated scope is accounted for.
    Closed {
        scope: UseScope,
        sites: Vec<UseSite>,
    },
    /// The closure is not proven: `observed` is what the candidate saw, and `reason` says what
    /// is missing. A candidate that requires closure is refused over this.
    Incomplete {
        scope: UseScope,
        observed: Vec<UseSite>,
        reason: String,
    },
    /// An access bridge is regenerated from its own proof and makes no incoming-use closure
    /// claim yet; bridge proof comments ride on this contract until 6.3 closes the census.
    BridgeRegenerationContract,
}

/// One ordering fact the candidate's text depends on at runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectKind {
    ClinitWriteOrder,
    ConstructorDelegation,
    CaptureWriteOrder,
    ArgumentEvaluationOrder,
    ObservableEffectBarrier,
    GuardCheckOrder,
}

/// One required effect, with the position in the class's evaluation order it must hold at.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectRequirement {
    pub kind: EffectKind,
    pub order: u32,
    pub anchor: Option<MemberFamilyPhysicalAnchor>,
    pub description: String,
}

/// One fact a candidate's correctness rests on, recorded so a later candidate that would break
/// it is refused. `PhysicalFact` names something the class file itself states and is freely
/// shareable — it never blocks another candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Dependency {
    PhysicalFact(PhysicalDefinitionId),
    SourceDeclarationVisible(Declaration),
    SourceSpellingPreserved(Slot),
}

/// The identity of one state of the class text: a generation the ledger assigns, the text's byte
/// length, and the blake3 digest of its UTF-8 bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextRevision {
    pub generation: u64,
    pub byte_len: usize,
    pub digest: [u8; 32],
}

impl TextRevision {
    /// The revision of `text` at `generation`.
    pub fn for_text(generation: u64, text: &str) -> Self {
        Self {
            generation,
            byte_len: text.len(),
            digest: blake3::hash(text.as_bytes()).into(),
        }
    }
}

/// One paired span of an assembled text: `old` is what the base text had there, `new` is where
/// the assembled text now carries the result. Everything outside the paired spans must be
/// byte-for-byte verbatim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairedSpan {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// One local replacement of a [`Placement::LocalReplacements`] group: `old` is a range of the
/// bound text, `text` stands there instead, and `derived` states the spans it creates in `text`'s
/// own coordinates — the coordinates the edit's evidence was read in, before the edit is shifted
/// into place. An empty `old` inserts `text` at that cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalSourceEdit {
    pub old: Range<usize>,
    pub text: String,
    pub derived: Vec<MemberFamilyDerivedProjection>,
}

/// The exact source text [`Placement::OverrideAnnotations`] inserts ahead of each accepted method
/// declaration: the annotation on its own line, at the four-space member indentation the class
/// text spells. The facade charges its output budget from this same spelling.
pub const DIRECT_OVERRIDE_ANNOTATION: &str = "    @Override\n";

/// How the candidate's claims reach the text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Placement {
    /// First-pass member slots, before any text exists to edit.
    MemberSlots,
    /// A candidate whose text was already refused before it reached the ledger: `base` is the
    /// revision that check read, and `conflict` the diagnostic it retained. Nothing else of the
    /// refused candidate travels — no text, no spans, no origins — so the ledger answers it exactly
    /// as it answers a candidate that brought no text, up to and including its slot, hide and
    /// dependency checks, and then reports the retained diagnostic once `base` resolves against the
    /// bound revision. Carrying it through those checks is the point: a candidate whose claim the
    /// ledger refuses anyway is reported as that claim's conflict, and the retained diagnostic only
    /// answers when the claims do.
    Rejected {
        base: TextRevision,
        conflict: Box<Conflict>,
    },
    /// One local replacement: `text` stands where the base had `old`, and `derived` states the
    /// spans it creates in `text`'s own coordinates — the coordinates the replacement's own
    /// evidence was read in, before the replacement is shifted into place. An empty `old` inserts
    /// `text` at that cursor; the nested annotation's local buffer is one such insertion.
    LocalReplacement {
        base: TextRevision,
        old: Range<usize>,
        text: String,
        derived: Vec<MemberFamilyDerivedProjection>,
    },
    /// Several disjoint local replacements in one transaction: each edit states its own range of
    /// the bound text, the text that stands there instead, and the derived spans in that text's
    /// own coordinates. The edits arrive ascending by `(start, end)` — the order their ranges hold
    /// in the bound text — everything outside them is kept verbatim, and the placed spans keep
    /// edit order and, within one edit, the order it stated them in. An empty edit list places the
    /// bound text unchanged.
    LocalReplacements {
        base: TextRevision,
        edits: Vec<LocalSourceEdit>,
        /// Spans proven against the carried bytes of the bound text itself — bytes the candidate
        /// keeps verbatim while it rewrites elsewhere, such as a class declaration that the
        /// methods it rewrites left in place. Each range is stated in `base`'s coordinates, must
        /// name bytes no edit replaces, and is emitted, in this list's order, ahead of every span
        /// the edits place.
        carried_derived: Vec<MemberFamilyDerivedProjection>,
    },
    /// Replacements by the writer of the exact text they produce: `edits` are `(old, replacement)`
    /// pairs ascending by `(start, end)` over the bound text, so every byte they leave stands
    /// verbatim, and `derived` states the origins the writer recorded in that post-edit text's own
    /// coordinates — the coordinates its evidence was read in. A stated range may cross bytes an
    /// edit rewrote and bytes it kept: the vector is one ordered whole read in the assembled
    /// coordinates, so it neither fragments into one origin per replacement nor borrows a range of
    /// preserved bytes. The placement carries no text of its own; the ledger composes the text from
    /// the edits and checks every stated range against exactly those bytes. An empty `old` inserts
    /// its replacement at that cursor.
    WriterReplacements {
        base: TextRevision,
        edits: Vec<(Range<usize>, String)>,
        derived: Vec<MemberFamilyDerivedProjection>,
    },
    /// One ordered group of insertions of [`DIRECT_OVERRIDE_ANNOTATION`] into the base text: each
    /// offset names a place in the base revision and the annotation is inserted there, in list
    /// order. The caller reads the offsets off the base text itself, so they arrive ascending; one
    /// offset listed twice is two insertions at one place, refused as the overlap it is
    /// ([`Conflict::OverlappingTextEdit`]), exactly as two zero-width paired spans are.
    OverrideAnnotations {
        base: TextRevision,
        offsets: Vec<usize>,
    },
}

/// Which coordinates one local group states the origins it places in. A group whose edits each
/// name spans inside their own replacement text reads them there, and each is shifted into place
/// with the replacement it was read in; that group also carries the spans it proved against bytes
/// of the bound text it keeps verbatim. A group whose writer recorded its spans in the exact
/// post-edit text names them there, and they are checked against those assembled bytes unchanged.
/// One call reads one of the two, never both.
enum LocalOrigins<'a> {
    PerEdit(&'a [MemberFamilyDerivedProjection]),
    Placed(&'a [MemberFamilyDerivedProjection]),
}

/// One candidate a channel proposes to commit.
#[derive(Clone, Debug)]
pub struct CandidatePlan<P> {
    pub channel: ProjectionKind,
    pub primary: Declaration,
    pub uses: RelatedUses,
    pub effects: Vec<EffectRequirement>,
    pub dependencies: Vec<Dependency>,
    pub edits: Vec<Edit<P>>,
    pub placement: Placement,
    /// When true, [`RelatedUses::Incomplete`] refuses the candidate. The gate is opt-in:
    /// [`RelatedUses::BridgeRegenerationContract`] passes it because it states no closure claim.
    pub require_closed_uses: bool,
}

/// Why one candidate was refused. Every variant names the collision precisely enough for the
/// channel to re-plan without re-deriving it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Conflict {
    IncompleteUseClosure {
        candidate: ProjectionKind,
        reason: String,
    },
    DuplicateCandidateEdit {
        candidate: ProjectionKind,
        slot: Slot,
    },
    DuplicateCandidateHide {
        candidate: ProjectionKind,
        target: Declaration,
    },
    CandidateSelfConflict {
        candidate: ProjectionKind,
        target: Declaration,
    },
    SameSlotWrite {
        candidate: ProjectionKind,
        existing: CommitId,
        existing_channel: ProjectionKind,
        slot: Slot,
    },
    WriteHiddenTarget {
        candidate: ProjectionKind,
        existing: CommitId,
        existing_channel: ProjectionKind,
        target: Declaration,
        slot: Slot,
    },
    HideWrittenTarget {
        candidate: ProjectionKind,
        existing: CommitId,
        existing_channel: ProjectionKind,
        target: Declaration,
        slot: Slot,
    },
    SharedHide {
        candidate: ProjectionKind,
        existing: CommitId,
        existing_channel: ProjectionKind,
        target: Declaration,
    },
    ChildScopeConflict {
        candidate: ProjectionKind,
        existing: CommitId,
        existing_channel: ProjectionKind,
        child: PhysicalDefinitionId,
    },
    BrokenDependency {
        candidate: ProjectionKind,
        existing: CommitId,
        existing_channel: ProjectionKind,
        dependency: Dependency,
    },
    TextNotBound {
        candidate: ProjectionKind,
    },
    StaleTextRevision {
        candidate: ProjectionKind,
        expected: TextRevision,
        actual: TextRevision,
    },
    InvalidByteRange {
        candidate: ProjectionKind,
        start: usize,
        end: usize,
        text_len: usize,
    },
    OverlappingTextEdit {
        candidate: ProjectionKind,
        first: Range<usize>,
        second: Range<usize>,
    },
    NonVerbatimAssemblyGap {
        candidate: ProjectionKind,
        gap_old: Range<usize>,
        gap_new: Range<usize>,
    },
    InvalidDerivedRange {
        candidate: ProjectionKind,
        start: usize,
        end: usize,
        text_len: usize,
    },
}

/// The monotonic id of one committed candidate, assigned by the ledger in commit order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommitId(pub u64);

/// The payload-erased record one committed candidate leaves in the ledger. The ledger stores
/// these, so it never has to be generic over a channel's payload type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub id: CommitId,
    pub channel: ProjectionKind,
    pub primary: Declaration,
    pub uses: RelatedUses,
    pub effects: Vec<EffectRequirement>,
    pub dependencies: Vec<Dependency>,
    pub written_slots: Vec<Slot>,
    pub hidden_targets: Vec<(Declaration, HiddenRendering)>,
    pub markers: Vec<String>,
    pub origins: Vec<OriginSeed>,
    pub text_revision_after: Option<TextRevision>,
}

/// One accepted candidate, ready for the adapter to install.
#[derive(Clone, Debug)]
pub struct CommittedCandidate<P> {
    pub receipt: Receipt,
    /// The accepted edits, payloads included.
    pub edits: Vec<Edit<P>>,
    /// The class text after the candidate's placement, when the placement produced one.
    pub new_text: Option<String>,
    /// The candidate's own derived spans, in the new text's coordinates.
    pub placed_derived: Vec<MemberFamilyDerivedProjection>,
    /// Derived spans of earlier commits that survive the candidate's edits, relocated into the
    /// new text's coordinates. A span whose bytes the candidate replaced is dropped here — those
    /// bytes require an explicit new origin, which the candidate owes as its own placed span.
    pub relocated_prior_derived: Vec<(CommitId, MemberFamilyDerivedProjection)>,
}

/// The fully checked outcome of one candidate: what [`ClassModificationPlan::commit`] would
/// record, computed without touching the ledger.
#[derive(Clone, Debug)]
pub struct ValidatedPlan {
    pub receipt: Receipt,
    pub new_text: Option<String>,
    pub placed_derived: Vec<MemberFamilyDerivedProjection>,
    pub relocated_prior_derived: Vec<(CommitId, MemberFamilyDerivedProjection)>,
    pub relocated_prior_metadata: Vec<ClassSourceMetadataOrigin>,
    /// The slot claims the candidate would take, as (ownership key, slot) pairs.
    pub slot_claims: Vec<(SlotKey, Slot)>,
    /// The hide claims the candidate would take, as (ownership key, rendering) pairs.
    pub hide_claims: Vec<(DeclarationKey, HiddenRendering)>,
}

/// Who owns one slot right now. The written slot itself is kept on the receipt; the map only
/// answers who to report.
#[derive(Clone, Debug)]
struct SlotOwner {
    commit: CommitId,
    channel: ProjectionKind,
}

/// Who hides one declaration right now. The rendering each hide was committed with is kept on
/// the receipt; the map only answers who to report.
#[derive(Clone, Debug)]
struct HiddenOwner {
    commit: CommitId,
    channel: ProjectionKind,
}

/// One applied text edit in relocation form.
#[derive(Clone, Debug)]
struct AppliedEdit {
    old: Range<usize>,
    new_len: usize,
}

/// The placement engine's answer, before it is published as a [`ValidatedPlan`].
struct PlacementOutcome {
    new_text: Option<String>,
    placed_derived: Vec<MemberFamilyDerivedProjection>,
    relocated_prior_derived: Vec<(CommitId, MemberFamilyDerivedProjection)>,
    relocated_prior_metadata: Vec<ClassSourceMetadataOrigin>,
    text_revision_after: Option<TextRevision>,
}

/// The ownership ledger of one class's finite modification plan.
///
/// The ledger stores receipts (never payloads) plus three claim tables: slot ownership, hidden
/// declarations, and the derived/metadata spans currently alive in the text. Every check is a
/// point lookup against those tables or a scan over the receipt vector in commit order, so the
/// conflicts it reports are deterministic.
#[derive(Clone, Default)]
pub struct ClassModificationPlan {
    committed: Vec<Receipt>,
    slot_owners: HashMap<SlotKey, SlotOwner>,
    hidden: HashMap<DeclarationKey, HiddenOwner>,
    text: Option<String>,
    text_revision: Option<TextRevision>,
    live_derived: Vec<(CommitId, MemberFamilyDerivedProjection)>,
    live_metadata: Vec<ClassSourceMetadataOrigin>,
    next_commit_id: u64,
    next_generation: u64,
}

/// Why a budgeted [`ClassModificationPlan::commit_with_budget`] did not commit.
#[derive(Clone, Debug)]
pub enum CommitFailure {
    /// A structural, slot, hide, dependency, or placement conflict rejected the candidate before
    /// any byte or ledger field was mutated.
    Conflict(Box<Conflict>),
    /// A budget or cancellation stop prevented charging the candidate's output bytes before any
    /// ledger field was mutated.
    Stopped(ReaderError),
}

impl ClassModificationPlan {
    fn apply_validated<P>(
        &mut self,
        validated: ValidatedPlan,
        edits: Vec<Edit<P>>,
    ) -> CommittedCandidate<P> {
        let commit_id = validated.receipt.id;
        let channel = validated.receipt.channel;

        for (key, _) in &validated.slot_claims {
            self.slot_owners.insert(
                key.clone(),
                SlotOwner {
                    commit: commit_id,
                    channel,
                },
            );
        }
        for (key, _) in &validated.hide_claims {
            self.hidden.insert(
                key.clone(),
                HiddenOwner {
                    commit: commit_id,
                    channel,
                },
            );
        }
        if let Some(new_text) = validated.new_text.clone() {
            self.text = Some(new_text);
            self.text_revision = validated.receipt.text_revision_after;
            self.next_generation += 1;
            let mut live = validated.relocated_prior_derived.clone();
            live.extend(
                validated
                    .placed_derived
                    .iter()
                    .map(|projection| (commit_id, projection.clone())),
            );
            self.live_derived = live;
            self.live_metadata = validated.relocated_prior_metadata.clone();
        }
        self.committed.push(validated.receipt.clone());
        self.next_commit_id += 1;

        CommittedCandidate {
            receipt: validated.receipt,
            edits,
            new_text: validated.new_text,
            placed_derived: validated.placed_derived,
            relocated_prior_derived: validated.relocated_prior_derived,
        }
    }
}

#[allow(clippy::result_large_err)]
impl ClassModificationPlan {
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds the ledger to `text`, assigning it the next generation. Re-binding is how a caller
    /// registers a text the ledger did not produce; it does not touch committed claims or derived
    /// spans, so a caller that replaces the text outside the ledger must reconcile those itself.
    pub fn bind_text(&mut self, text: &str) -> TextRevision {
        let revision = TextRevision::for_text(self.next_generation, text);
        self.next_generation += 1;
        self.text = Some(text.to_string());
        self.text_revision = Some(revision);
        revision
    }

    /// The bound revision, hashing `text` only on the first call; later calls answer the cached
    /// revision whatever text they are handed.
    pub fn ensure_text_bound(&mut self, text: &str) -> TextRevision {
        match self.text_revision {
            Some(revision) => revision,
            None => self.bind_text(text),
        }
    }

    /// The placement for text a writer has just assembled: binds `base_text` exactly as
    /// [`ClassModificationPlan::ensure_text_bound`] does, then states the writer's own text as the
    /// group of local replacements it is over the bound bytes.
    ///
    /// The spans may arrive in any order. When they survive the canonical pair check against the
    /// bytes the ledger actually holds — every range valid UTF-8, no two spans colliding, every
    /// byte outside them verbatim — the answer is [`Placement::WriterReplacements`], their
    /// replacements read off `text` in `old` order, and the assembled text itself is dropped: the
    /// ledger composes it back from the pairs. The first conflict of that check otherwise rides
    /// along as [`Placement::Rejected`] with the revision it was read at, so the ledger reports it
    /// after its slot, hide and dependency checks and after resolving that revision, before it
    /// places a byte.
    ///
    /// The caller forwards the candidate's own facts; acceptance stays the ledger's.
    pub fn paired_writer_placement(
        &mut self,
        candidate: ProjectionKind,
        base_text: &str,
        text: String,
        derived: Vec<MemberFamilyDerivedProjection>,
        edits: Vec<PairedSpan>,
    ) -> Placement {
        let base = self.ensure_text_bound(base_text);
        let bound = self
            .text
            .as_deref()
            .expect("binding a text always stores it");
        // The conflict this preflight finds is kept, never acted on: the ledger decides on
        // acceptance, and only after the candidate's own claims are checked.
        match canonical_pairs(candidate, bound, &text, &edits) {
            Ok(pairs) => Placement::WriterReplacements {
                base,
                edits: pairs
                    .into_iter()
                    .map(|span| (span.old.clone(), text[span.new.clone()].to_string()))
                    .collect(),
                derived,
            },
            Err(conflict) => Placement::Rejected {
                base,
                conflict: Box::new(conflict),
            },
        }
    }

    /// The class text the ledger currently holds, when one is bound.
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// The bound revision, when the ledger holds text.
    pub fn text_revision(&self) -> Option<TextRevision> {
        self.text_revision
    }

    /// Every committed candidate's payload-erased receipt, in commit order.
    pub fn committed(&self) -> &[Receipt] {
        &self.committed
    }

    /// The derived spans currently alive in the text, in claim order.
    pub fn live_derived(&self) -> &[(CommitId, MemberFamilyDerivedProjection)] {
        &self.live_derived
    }

    /// The metadata-backed declaration spans currently alive in the bound text.
    pub fn live_metadata(&self) -> &[ClassSourceMetadataOrigin] {
        &self.live_metadata
    }

    /// Seeds metadata-backed declaration spans recorded directly from the class emitter's write
    /// cursor over the currently bound text. Deduplicates identical entries; ignores spans that
    /// do not fall on valid UTF-8 boundaries of the bound text.
    pub fn seed_bound_metadata(
        &mut self,
        records: impl IntoIterator<Item = ClassSourceMetadataOrigin>,
    ) {
        let Some(text) = self.text.as_deref() else {
            return;
        };
        for record in records {
            if record.start > record.end || text.get(record.start..record.end).is_none() {
                continue;
            }
            if !self.live_metadata.contains(&record) {
                self.live_metadata.push(record);
            }
        }
    }

    /// Appends derived spans that already name slices of the bound text.
    ///
    /// The bound text, slot owners, and receipts stay as they are. A span is skipped unless
    /// `start <= end` and `text.get(start..end)` is `Some`. A span already live with the same
    /// kind, start, end, and anchors is not appended again. Spans that are appended share one
    /// new [`CommitId`], and `next_commit_id` advances so the next real commit does not reuse it.
    pub fn append_bound_derived(
        &mut self,
        records: impl IntoIterator<Item = MemberFamilyDerivedProjection>,
    ) {
        let Some(text) = self.text.as_deref() else {
            return;
        };
        let commit = CommitId(self.next_commit_id);
        let mut appended = false;
        for record in records {
            if record.start > record.end || text.get(record.start..record.end).is_none() {
                continue;
            }
            let already = self.live_derived.iter().any(|(_, live)| {
                live.kind == record.kind
                    && live.start == record.start
                    && live.end == record.end
                    && live.anchors == record.anchors
            });
            if already {
                continue;
            }
            self.live_derived.push((commit, record));
            appended = true;
        }
        if appended {
            self.next_commit_id += 1;
        }
    }

    /// Checks one candidate against the ledger and computes everything a commit would record,
    /// without touching the ledger: the dry run [`ClassModificationPlan::commit`] applies.
    pub fn validate<P>(&self, candidate: &CandidatePlan<P>) -> Result<ValidatedPlan, Conflict> {
        let channel = candidate.channel;

        if candidate.require_closed_uses
            && let RelatedUses::Incomplete { reason, .. } = &candidate.uses
        {
            return Err(Conflict::IncompleteUseClosure {
                candidate: channel,
                reason: reason.clone(),
            });
        }

        // Generic projection channels rewrite declarations whose meaning their class's own use
        // sites decide, so they only commit on a positively stated closure over those sites.
        // Anything else — an unproven closure, a no-uses shortcut, or a gate left off — is a
        // refusal, never a silent admission.
        if matches!(
            channel,
            ProjectionKind::GenericCallComponent | ProjectionKind::DeclaredGenericTypes
        ) && (!candidate.require_closed_uses
            || !matches!(candidate.uses, RelatedUses::Closed { .. }))
        {
            let reason = if !matches!(candidate.uses, RelatedUses::Closed { .. }) {
                "the generic projection stated no closed use set".to_owned()
            } else {
                "the generic projection did not require a closed use set".to_owned()
            };
            return Err(Conflict::IncompleteUseClosure {
                candidate: channel,
                reason,
            });
        }

        // Within one candidate every claim must be unique, and the candidate must not hide what
        // it itself writes.
        let mut seen_slots: HashMap<SlotKey, Slot> = HashMap::new();
        let mut seen_hides: HashMap<DeclarationKey, Declaration> = HashMap::new();
        for edit in &candidate.edits {
            match edit {
                Edit::Write { slot, .. } => {
                    let key = slot.key();
                    if seen_slots.contains_key(&key) {
                        return Err(Conflict::DuplicateCandidateEdit {
                            candidate: channel,
                            slot: slot.clone(),
                        });
                    }
                    seen_slots.insert(key, slot.clone());
                }
                Edit::Hide { target, .. } => {
                    let key = target.key();
                    if seen_hides.contains_key(&key) {
                        return Err(Conflict::DuplicateCandidateHide {
                            candidate: channel,
                            target: target.clone(),
                        });
                    }
                    seen_hides.insert(key, target.clone());
                }
                Edit::Marker { .. } => {}
            }
        }
        for (key, target) in &seen_hides {
            if seen_slots.values().any(|slot| {
                &slot.owner_key() == key
                    || matches!(target, Declaration::Child(def) if slot.owner_definition() == def)
            }) {
                return Err(Conflict::CandidateSelfConflict {
                    candidate: channel,
                    target: target.clone(),
                });
            }
        }

        // Check the candidate's own dependencies against already-committed claims so
        // dependency contracts hold symmetrically in both commit orders.
        for dependency in &candidate.dependencies {
            match dependency {
                Dependency::PhysicalFact(_) => {}
                Dependency::SourceDeclarationVisible(decl) => {
                    if let Some(hidden) = self.hidden.get(&decl.key()) {
                        return Err(Conflict::BrokenDependency {
                            candidate: channel,
                            existing: hidden.commit,
                            existing_channel: hidden.channel,
                            dependency: dependency.clone(),
                        });
                    }
                }
                Dependency::SourceSpellingPreserved(slot) => {
                    if let Some(owner) = self.slot_owners.get(&slot.key()) {
                        return Err(Conflict::BrokenDependency {
                            candidate: channel,
                            existing: owner.commit,
                            existing_channel: owner.channel,
                            dependency: dependency.clone(),
                        });
                    }
                }
            }
        }

        // Cross-candidate checks, in the candidate's own edit order.
        for edit in &candidate.edits {
            match edit {
                Edit::Write { slot, compose, .. } => {
                    let key = slot.key();
                    if let Some(owner) = self.slot_owners.get(&key) {
                        let composes = compose
                            .is_some_and(|contract| contract.composes_over(&key, owner.channel));
                        if !composes {
                            return Err(Conflict::SameSlotWrite {
                                candidate: channel,
                                existing: owner.commit,
                                existing_channel: owner.channel,
                                slot: slot.clone(),
                            });
                        }
                    }
                    let owner_key = slot.owner_key();
                    if let Some(hidden) = self.hidden.get(&owner_key) {
                        return Err(match slot.owner_declaration() {
                            Declaration::Child(definition) => Conflict::ChildScopeConflict {
                                candidate: channel,
                                existing: hidden.commit,
                                existing_channel: hidden.channel,
                                child: definition,
                            },
                            target => Conflict::WriteHiddenTarget {
                                candidate: channel,
                                existing: hidden.commit,
                                existing_channel: hidden.channel,
                                target,
                                slot: slot.clone(),
                            },
                        });
                    }
                    let child_def = slot.owner_definition();
                    if let Some(hidden) = self.hidden.get(&DeclarationKey::Child(child_def.clone()))
                    {
                        return Err(Conflict::ChildScopeConflict {
                            candidate: channel,
                            existing: hidden.commit,
                            existing_channel: hidden.channel,
                            child: child_def.clone(),
                        });
                    }
                    for receipt in &self.committed {
                        for dependency in &receipt.dependencies {
                            if let Dependency::SourceSpellingPreserved(claimed) = dependency
                                && claimed.key() == key
                            {
                                return Err(Conflict::BrokenDependency {
                                    candidate: channel,
                                    existing: receipt.id,
                                    existing_channel: receipt.channel,
                                    dependency: dependency.clone(),
                                });
                            }
                        }
                    }
                }
                Edit::Hide { target, .. } => {
                    let key = target.key();
                    if let Some(hidden) = self.hidden.get(&key) {
                        return Err(Conflict::SharedHide {
                            candidate: channel,
                            existing: hidden.commit,
                            existing_channel: hidden.channel,
                            target: target.clone(),
                        });
                    }
                    // The written-slot scan walks the receipts in commit order, so the reported
                    // collision is deterministic.
                    if let Some((receipt, written)) = self.committed.iter().find_map(|receipt| {
                        receipt
                            .written_slots
                            .iter()
                            .find(|slot| {
                                slot.owner_key() == key
                                    || matches!(target, Declaration::Child(def) if slot.owner_definition() == def)
                            })
                            .map(|slot| (receipt, slot))
                    }) {
                        return Err(match target {
                            Declaration::Child(definition) => Conflict::ChildScopeConflict {
                                candidate: channel,
                                existing: receipt.id,
                                existing_channel: receipt.channel,
                                child: definition.clone(),
                            },
                            target => Conflict::HideWrittenTarget {
                                candidate: channel,
                                existing: receipt.id,
                                existing_channel: receipt.channel,
                                target: target.clone(),
                                slot: written.clone(),
                            },
                        });
                    }
                    for receipt in &self.committed {
                        for dependency in &receipt.dependencies {
                            if let Dependency::SourceDeclarationVisible(claimed) = dependency
                                && claimed.key() == key
                            {
                                return Err(Conflict::BrokenDependency {
                                    candidate: channel,
                                    existing: receipt.id,
                                    existing_channel: receipt.channel,
                                    dependency: dependency.clone(),
                                });
                            }
                        }
                    }
                }
                Edit::Marker { .. } => {}
            }
        }

        let outcome = self.checked_placement(channel, &candidate.placement)?;

        let mut written_slots = Vec::new();
        let mut hidden_targets = Vec::new();
        let mut markers = Vec::new();
        let mut origins = Vec::new();
        let mut slot_claims = Vec::new();
        let mut hide_claims = Vec::new();
        for edit in &candidate.edits {
            match edit {
                Edit::Write {
                    slot,
                    origins: seeded,
                    ..
                } => {
                    written_slots.push(slot.clone());
                    slot_claims.push((slot.key(), slot.clone()));
                    origins.extend(seeded.iter().cloned());
                }
                Edit::Hide {
                    target,
                    rendering,
                    origins: seeded,
                } => {
                    hidden_targets.push((target.clone(), *rendering));
                    hide_claims.push((target.key(), *rendering));
                    origins.extend(seeded.iter().cloned());
                }
                Edit::Marker {
                    line,
                    origins: seeded,
                } => {
                    markers.push(line.clone());
                    origins.extend(seeded.iter().cloned());
                }
            }
        }

        Ok(ValidatedPlan {
            receipt: Receipt {
                id: CommitId(self.next_commit_id),
                channel,
                primary: candidate.primary.clone(),
                uses: candidate.uses.clone(),
                effects: candidate.effects.clone(),
                dependencies: candidate.dependencies.clone(),
                written_slots,
                hidden_targets,
                markers,
                origins,
                text_revision_after: outcome.text_revision_after,
            },
            new_text: outcome.new_text,
            placed_derived: outcome.placed_derived,
            relocated_prior_derived: outcome.relocated_prior_derived,
            relocated_prior_metadata: outcome.relocated_prior_metadata,
            slot_claims,
            hide_claims,
        })
    }

    /// Checks and commits one candidate atomically: any [`Conflict`] leaves every ledger field —
    /// receipts, ownership tables, text and live derived spans — exactly as it was.
    ///
    /// On success the composing contracts transfer the written slot's ownership to this commit;
    /// none of them registers a hide.
    ///
    /// A fold that re-projects a unit an earlier channel already processed does **not** re-emit
    /// that channel's hides: `assert_statements` may have hidden the assert switch field in a
    /// first pass, and a later `member_fold` candidate carries the already-committed
    /// `projection_inputs` hidden fields instead of a second [`Edit::Hide`]. Inheritance is a
    /// read of the ledger, never a new claim, and `commit` stays strict on
    /// [`Conflict::SharedHide`]: a second `Edit::Hide` for an already-hidden target — even with
    /// the same [`HiddenRendering`] — is always refused.
    pub fn commit<P>(
        &mut self,
        candidate: CandidatePlan<P>,
    ) -> Result<CommittedCandidate<P>, Conflict> {
        let validated = self.validate(&candidate)?;
        Ok(self.apply_validated(validated, candidate.edits))
    }

    /// Atomically validates one candidate, polls the run and charges its `OutputBytes` cost
    /// computed from the validated plan, and applies it only after every check succeeds.
    ///
    /// Both a [`Conflict`] and a budget/cancellation stop leave every ledger field — receipts,
    /// slot owners, hidden declarations, bound text, revision and live derived spans — unchanged.
    pub fn commit_with_budget<P>(
        &mut self,
        candidate: CandidatePlan<P>,
        budget: &mut Budget,
        output_bytes: impl FnOnce(&ValidatedPlan) -> u64,
    ) -> Result<CommittedCandidate<P>, CommitFailure> {
        let validated = self
            .validate(&candidate)
            .map_err(|conflict| CommitFailure::Conflict(Box::new(conflict)))?;
        budget.poll().map_err(CommitFailure::Stopped)?;
        let bytes = output_bytes(&validated);
        if bytes > 0 {
            budget
                .charge(CountedBudgetDimension::OutputBytes, bytes)
                .map_err(CommitFailure::Stopped)?;
        }
        Ok(self.apply_validated(validated, candidate.edits))
    }

    /// Runs the placement engine for one candidate.
    fn checked_placement(
        &self,
        candidate: ProjectionKind,
        placement: &Placement,
    ) -> Result<PlacementOutcome, Conflict> {
        match placement {
            Placement::MemberSlots => Ok(PlacementOutcome {
                new_text: None,
                placed_derived: Vec::new(),
                relocated_prior_derived: Vec::new(),
                relocated_prior_metadata: Vec::new(),
                text_revision_after: None,
            }),
            // The candidate was refused before it reached the ledger, so nothing of it is placed:
            // its revision is resolved exactly where a text-bearing placement would resolve it,
            // and only then is the retained reason reported. The claim checks above have already
            // answered, which is why a refusal loses to a slot, hide or dependency conflict.
            Placement::Rejected { base, conflict } => {
                self.bound_text(candidate, *base)?;
                Err(conflict.as_ref().clone())
            }
            Placement::LocalReplacement {
                base,
                old,
                text,
                derived,
            } => self.place_local_edits(
                candidate,
                *base,
                std::iter::once((old, text.as_str(), derived.as_slice())),
                LocalOrigins::PerEdit(&[]),
            ),
            Placement::LocalReplacements {
                base,
                edits,
                carried_derived,
            } => self.place_local_edits(
                candidate,
                *base,
                edits
                    .iter()
                    .map(|edit| (&edit.old, edit.text.as_str(), edit.derived.as_slice())),
                LocalOrigins::PerEdit(carried_derived),
            ),
            // The edits carry no origins of their own: the writer stated one vector in the text
            // its edits produce, so the group feeds the composition loop no fragment origin and
            // no preserved-byte origin, and the vector is checked against the composed bytes.
            Placement::WriterReplacements {
                base,
                edits,
                derived,
            } => self.place_local_edits(
                candidate,
                *base,
                edits
                    .iter()
                    .map(|(old, text)| (old, text.as_str(), &[][..])),
                LocalOrigins::Placed(derived),
            ),
            Placement::OverrideAnnotations { base, offsets } => {
                let base_text = self.bound_text(candidate, *base)?;
                // The gap up to each offset is copied as it is reached, so the same `get` answers
                // the order and the boundary: an offset behind the copy cursor, past the text, or
                // inside a character yields no gap and refuses the whole group before it places a
                // byte. Repeating the offset just accepted is two insertions at one place, which is
                // the overlap two zero-width paired spans are refused for.
                let mut placed = String::with_capacity(
                    base_text.len() + DIRECT_OVERRIDE_ANNOTATION.len() * offsets.len(),
                );
                let mut applied: Vec<AppliedEdit> = Vec::with_capacity(offsets.len());
                let mut cursor = 0;
                for offset in offsets {
                    if applied
                        .last()
                        .is_some_and(|insertion| insertion.old.start == *offset)
                    {
                        return Err(Conflict::OverlappingTextEdit {
                            candidate,
                            first: *offset..*offset,
                            second: *offset..*offset,
                        });
                    }
                    let Some(gap) = base_text.get(cursor..*offset) else {
                        return Err(Conflict::InvalidByteRange {
                            candidate,
                            start: cursor,
                            end: *offset,
                            text_len: base_text.len(),
                        });
                    };
                    placed.push_str(gap);
                    placed.push_str(DIRECT_OVERRIDE_ANNOTATION);
                    cursor = *offset;
                    applied.push(AppliedEdit {
                        old: *offset..*offset,
                        new_len: DIRECT_OVERRIDE_ANNOTATION.len(),
                    });
                }
                placed.push_str(&base_text[cursor..]);
                Ok(self.placed_text(placed, &applied, Vec::new()))
            }
        }
    }

    /// Resolves one placement's `base` against the ledger: the candidate's base must be the bound
    /// revision, whose own bytes are the coordinates every range it states is read in — and the
    /// one a [`Placement::Rejected`] candidate was refused at.
    fn bound_text(&self, candidate: ProjectionKind, base: TextRevision) -> Result<&str, Conflict> {
        let bound = self
            .text_revision
            .ok_or(Conflict::TextNotBound { candidate })?;
        if base != bound {
            return Err(Conflict::StaleTextRevision {
                candidate,
                expected: bound,
                actual: base,
            });
        }
        Ok(self
            .text
            .as_deref()
            .expect("a bound text revision always carries its text"))
    }

    /// Places one ordered group of local replacements into the bound text: `(old, text, derived)`
    /// per edit, borrowed so no payload is copied to feed this one routine and a single
    /// replacement is just the one-edit group. The edits arrive ascending by `(start, end)`, so the
    /// bytes between them are copied verbatim as the copy cursor reaches each one; a range that
    /// does not lie ahead of the cursor yields no gap and refuses the whole group before a byte is
    /// placed, which is why no second ordering pass is needed here. A group that states its spans
    /// per edit names bytes of their own replacement as the channel read them, so they are
    /// validated there: one that leaves the replacement is refused even where its shifted bytes
    /// would land on boundaries of the surrounding text. Each accepted edit becomes one
    /// [`AppliedEdit`], in the same order, so prior spans relocate and the revision advances
    /// exactly as they do for one replacement.
    /// `origins` says which coordinates the group states its spans in, and owns the spans the
    /// group did not read per edit: a per-edit group also carries the spans the candidate proved
    /// against bytes of the bound text it keeps verbatim, each relocated through the edits just
    /// applied and refused unless it lands with the width it was proven at, so an edit that
    /// replaces part of it, or inserts inside it, costs the whole candidate its text; a placed
    /// group states one ordered vector in the text its own edits produce, checked against exactly
    /// those composed bytes before anything is published. One call reads one of the two.
    fn place_local_edits<'a, I>(
        &self,
        candidate: ProjectionKind,
        base: TextRevision,
        edits: I,
        origins: LocalOrigins<'_>,
    ) -> Result<PlacementOutcome, Conflict>
    where
        I: IntoIterator<
            Item = (
                &'a Range<usize>,
                &'a str,
                &'a [MemberFamilyDerivedProjection],
            ),
        >,
    {
        let base_text = self.bound_text(candidate, base)?;
        let mut placed = String::with_capacity(base_text.len());
        let mut placed_derived = Vec::new();
        let mut applied: Vec<AppliedEdit> = Vec::new();
        let mut cursor = 0;
        for (old, text, derived) in edits {
            if !valid_range(old, base_text) {
                return Err(Conflict::InvalidByteRange {
                    candidate,
                    start: old.start,
                    end: old.end,
                    text_len: base_text.len(),
                });
            }
            // Ascending ranges mean the previous one is the only one this edit can reach back
            // into: two insertions at one offset stay two insertions at one place, and an
            // insertion at an endpoint of the edit before it is legal.
            if let Some(previous) = applied.last()
                && ranges_conflict(&previous.old, old)
            {
                return Err(Conflict::OverlappingTextEdit {
                    candidate,
                    first: previous.old.clone(),
                    second: old.clone(),
                });
            }
            let Some(gap) = base_text.get(cursor..old.start) else {
                return Err(Conflict::InvalidByteRange {
                    candidate,
                    start: cursor,
                    end: old.start,
                    text_len: base_text.len(),
                });
            };
            placed.push_str(gap);
            let start = placed.len();
            placed.push_str(text);
            for projection in derived {
                if !valid_range(&(projection.start..projection.end), text) {
                    return Err(Conflict::InvalidDerivedRange {
                        candidate,
                        start: projection.start,
                        end: projection.end,
                        text_len: text.len(),
                    });
                }
                placed_derived.push(MemberFamilyDerivedProjection {
                    kind: projection.kind,
                    start: start + projection.start,
                    end: start + projection.end,
                    anchors: projection.anchors.clone(),
                });
            }
            cursor = old.end;
            applied.push(AppliedEdit {
                old: old.clone(),
                new_len: text.len(),
            });
        }
        placed.push_str(&base_text[cursor..]);
        match origins {
            LocalOrigins::Placed(origins) => {
                // The edits are all applied to this `placed`, so the writer's ranges are checked
                // against exactly the bytes it recorded them in — one whole vector, crossing kept
                // and rewritten bytes alike, before any of it is published.
                checked_origins(candidate, origins, &placed)?;
                placed_derived.extend_from_slice(origins);
            }
            LocalOrigins::PerEdit(carried) => {
                // The carried spans were proven against the bound text, so they are stated there
                // and shift through the edits rather than being read off the placed text. The
                // edits are all applied by now, which is what lets the relocation answer for all
                // of them at once; one that does not keep the proven width has lost its bytes to
                // the candidate's own edits. They join the group's own spans in one vector and are
                // rotated ahead of them afterwards, so a group carrying none is the one vector it
                // was.
                let carried_len = carried.len();
                for projection in carried {
                    let old = projection.start..projection.end;
                    let relocated = (!old.is_empty() && valid_range(&old, base_text))
                        .then(|| relocate(&old, &applied))
                        .flatten()
                        .filter(|range| range.end - range.start == old.end - old.start);
                    let Some(range) = relocated else {
                        return Err(Conflict::InvalidDerivedRange {
                            candidate,
                            start: old.start,
                            end: old.end,
                            text_len: base_text.len(),
                        });
                    };
                    placed_derived.push(MemberFamilyDerivedProjection {
                        kind: projection.kind,
                        start: range.start,
                        end: range.end,
                        anchors: projection.anchors.clone(),
                    });
                }
                placed_derived.rotate_right(carried_len);
            }
        }
        Ok(self.placed_text(placed, &applied, placed_derived))
    }

    /// Publishes one accepted text: the spans the candidate placed, every live span relocated
    /// through the edits it applied, and the revision the ledger carries after it.
    fn placed_text(
        &self,
        text: String,
        applied: &[AppliedEdit],
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> PlacementOutcome {
        let relocated_prior_derived = self.relocate_live_derived(applied);
        let relocated_prior_metadata = self.relocate_live_metadata(applied);
        let text_revision_after = TextRevision::for_text(self.next_generation, &text);
        PlacementOutcome {
            new_text: Some(text),
            placed_derived: derived,
            relocated_prior_derived,
            relocated_prior_metadata,
            text_revision_after: Some(text_revision_after),
        }
    }

    fn relocate_live_metadata(&self, edits: &[AppliedEdit]) -> Vec<ClassSourceMetadataOrigin> {
        self.live_metadata
            .iter()
            .filter_map(|origin| {
                let old = origin.start..origin.end;
                let relocated = relocate(&old, edits).or_else(|| {
                    // When a post-assembly channel replaces an entire method/field declaration
                    // block verbatim at its exact range (e.g. anonymous body or constant naming),
                    // keep the metadata anchor over the replacement span.
                    let exact = edits
                        .iter()
                        .find(|edit| edit.old == old && edit.new_len > 0)?;
                    let mut start = old.start;
                    for prior in edits {
                        if prior.old.end <= old.start {
                            let delta =
                                prior.new_len as isize - (prior.old.end - prior.old.start) as isize;
                            start = (start as isize + delta) as usize;
                        }
                    }
                    Some(start..start + exact.new_len)
                })?;
                Some(ClassSourceMetadataOrigin {
                    kind: origin.kind,
                    start: relocated.start,
                    end: relocated.end,
                    anchor: origin.anchor.clone(),
                })
            })
            .collect()
    }

    /// Relocates every live derived span through one candidate's applied edits. A span whose
    /// bytes the candidate replaced is dropped: those bytes need an explicit new origin, which
    /// the candidate owes as one of its own placed spans. A method-body origin is dropped the
    /// same way when a zero-width insertion lands strictly inside it, because the grown slice
    /// would no longer be that recovered body. Other kinds still grow across such an insertion.
    fn relocate_live_derived(
        &self,
        edits: &[AppliedEdit],
    ) -> Vec<(CommitId, MemberFamilyDerivedProjection)> {
        self.live_derived
            .iter()
            .filter_map(|(commit, projection)| {
                let old = projection.start..projection.end;
                if projection.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                    && edits.iter().any(|edit| {
                        edit.old.start == edit.old.end
                            && old.start < edit.old.start
                            && edit.old.start < old.end
                    })
                {
                    return None;
                }
                relocate(&old, edits).map(|range| {
                    (
                        *commit,
                        MemberFamilyDerivedProjection {
                            kind: projection.kind,
                            start: range.start,
                            end: range.end,
                            anchors: projection.anchors.clone(),
                        },
                    )
                })
            })
            .collect()
    }
}

/// Relocates one carried byte range through one candidate's paired edits, answering `None` when
/// an edit replaced bytes inside the range — those bytes need an explicit new origin.
/// The relocation rule, exactly: an edit wholly before the carried range shifts both edges by its
/// delta (an insertion at the range's own start counts as before); an edit wholly after it leaves
/// the range alone; a zero-length insertion strictly inside a non-empty range grows its end; any
/// other edit replaces bytes the range was proven against and invalidates it. An empty carried
/// range at an insertion point shifts with the insertion. All arithmetic is UTF-8 byte offsets.
/// Every edit is stated in one revision's coordinates, so each relates to the carried range's
/// original edges while the shifts accumulate.
fn relocate(range: &Range<usize>, edits: &[AppliedEdit]) -> Option<Range<usize>> {
    let mut start = range.start;
    let mut end = range.end;
    for edit in edits {
        let delta = edit.new_len as isize - (edit.old.end - edit.old.start) as isize;
        if edit.old.end <= range.start {
            start = (start as isize + delta) as usize;
            end = (end as isize + delta) as usize;
        } else if edit.old.start >= range.end {
            // wholly after the carried range
        } else if edit.old.start == edit.old.end {
            end = (end as isize + delta) as usize;
        } else {
            return None;
        }
    }
    Some(start..end)
}

/// Whether one half-open byte range fits `text` and cuts it only at UTF-8 character boundaries.
fn valid_range(range: &Range<usize>, text: &str) -> bool {
    range.start <= range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end)
}

/// Checks one stated origin vector against the exact bytes it names: every range must fit `text`
/// and cut it only at UTF-8 character boundaries. A zero-width range is legal wherever it lands.
#[allow(clippy::result_large_err)]
fn checked_origins(
    candidate: ProjectionKind,
    origins: &[MemberFamilyDerivedProjection],
    text: &str,
) -> Result<(), Conflict> {
    for projection in origins {
        if !valid_range(&(projection.start..projection.end), text) {
            return Err(Conflict::InvalidDerivedRange {
                candidate,
                start: projection.start,
                end: projection.end,
                text_len: text.len(),
            });
        }
    }
    Ok(())
}

/// Whether two of one candidate's own edits collide where the engine could not order them: two
/// non-empty ranges overlap, two zero-length insertions share one offset, or an insertion sits
/// strictly inside a range. Adjacent ranges and insertions at an endpoint are legal.
fn ranges_conflict(a: &Range<usize>, b: &Range<usize>) -> bool {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => a.start == b.start,
        (true, false) => b.start < a.start && a.start < b.end,
        (false, true) => a.start < b.start && b.start < a.end,
        (false, false) => a.start < b.end && b.start < a.end,
    }
}

/// Reads one writer-assembled text's paired spans canonically, answering the first conflict the
/// pair check finds — the reason [`ClassModificationPlan::paired_writer_placement`] carries — and
/// the ordered references when there is none.
///
/// The spans state their ranges in the order the placement listed them, so a range diagnostic is
/// reported there — one span's `old` before its `new`, one span before the next — whatever order
/// the other checks read them in. One ordering then answers both remaining questions: which two
/// spans collide (two insertions at one offset do; adjacent ranges and an insertion at an endpoint
/// do not) and whether the bytes they leave survived. Every gap is compared verbatim — before the
/// first span, between consecutive spans and after the last one — so a text with no conflict here
/// is exactly the group of local replacements its spans describe, in `old` order.
#[allow(clippy::result_large_err)]
fn canonical_pairs<'a>(
    candidate: ProjectionKind,
    base_text: &str,
    text: &str,
    edits: &'a [PairedSpan],
) -> Result<Vec<&'a PairedSpan>, Conflict> {
    for span in edits {
        if !valid_range(&span.old, base_text) {
            return Err(Conflict::InvalidByteRange {
                candidate,
                start: span.old.start,
                end: span.old.end,
                text_len: base_text.len(),
            });
        }
        if !valid_range(&span.new, text) {
            return Err(Conflict::InvalidByteRange {
                candidate,
                start: span.new.start,
                end: span.new.end,
                text_len: text.len(),
            });
        }
    }

    let mut sorted: Vec<&PairedSpan> = edits.iter().collect();
    sorted.sort_by_key(|span| (span.old.start, span.old.end));
    if let Some(pair) = sorted
        .windows(2)
        .find(|pair| ranges_conflict(&pair[0].old, &pair[1].old))
    {
        return Err(Conflict::OverlappingTextEdit {
            candidate,
            first: pair[0].old.clone(),
            second: pair[1].old.clone(),
        });
    }

    let gap = |old_range: Range<usize>, new_range: Range<usize>| -> Option<Conflict> {
        if base_text.get(old_range.clone()) != text.get(new_range.clone()) {
            Some(Conflict::NonVerbatimAssemblyGap {
                candidate,
                gap_old: old_range,
                gap_new: new_range,
            })
        } else {
            None
        }
    };
    let mut old_cursor = 0;
    let mut new_cursor = 0;
    for span in &sorted {
        if let Some(error) = gap(old_cursor..span.old.start, new_cursor..span.new.start) {
            return Err(error);
        }
        old_cursor = span.old.end;
        new_cursor = span.new.end;
    }
    if let Some(error) = gap(old_cursor..base_text.len(), new_cursor..text.len()) {
        return Err(error);
    }
    Ok(sorted)
}

pub(crate) fn method_signature_origin(method: &PhysicalMethodId) -> OriginSeed {
    OriginSeed::Metadata(MemberFamilyPhysicalAnchor::MethodSignature {
        method: method.clone(),
    })
}

pub(crate) fn method_bci_origin(method: &PhysicalMethodId, bci: u32) -> OriginSeed {
    OriginSeed::MethodBci {
        method: method.clone(),
        bci,
    }
}

pub(crate) fn field_anchor(field: &PhysicalMemberId, index: u64) -> OriginSeed {
    OriginSeed::Metadata(MemberFamilyPhysicalAnchor::Field {
        field: field.clone(),
        index,
    })
}

pub(crate) fn class_definition_origin(definition: &PhysicalDefinitionId) -> OriginSeed {
    OriginSeed::Metadata(MemberFamilyPhysicalAnchor::ClassDefinition {
        definition: definition.clone(),
    })
}

pub(crate) fn member_slots_plan(
    channel: ProjectionKind,
    primary: Declaration,
    uses: RelatedUses,
    effects: Vec<EffectRequirement>,
    edits: Vec<Edit<()>>,
    require_closed_uses: bool,
) -> CandidatePlan<()> {
    CandidatePlan {
        channel,
        primary,
        uses,
        effects,
        dependencies: Vec::new(),
        edits,
        placement: Placement::MemberSlots,
        require_closed_uses,
    }
}

impl ClassModificationPlan {
    pub(crate) fn method_body_written(&self, method: &PhysicalMethodId) -> bool {
        self.committed().iter().any(|receipt| {
            receipt
                .written_slots
                .iter()
                .any(|slot| matches!(slot, Slot::MethodBody { id, .. } if id == method))
        })
    }

    pub(crate) fn method_declaration_written(&self, method: &PhysicalMethodId) -> bool {
        self.committed().iter().any(|receipt| {
            receipt
                .written_slots
                .iter()
                .any(|slot| matches!(slot, Slot::MethodDeclaration { id, .. } if id == method))
        })
    }

    pub(crate) fn declaration_hidden(&self, key_method: &PhysicalMethodId) -> bool {
        self.committed().iter().any(|receipt| {
            receipt.hidden_targets.iter().any(
                |(target, _)| matches!(target, Declaration::Method { id, .. } if id == key_method),
            )
        })
    }
}

pub(crate) fn bind_report_class_map(
    report: &mut crate::class_unit::source_model::ClassSourceReport,
    plan: &ClassModificationPlan,
) {
    let records = plan
        .live_derived()
        .iter()
        .map(|(_, projection)| projection.clone())
        .collect();
    let metadata = plan.live_metadata().to_vec();
    report.class_map = crate::class_unit::ClassSourceMap::bind_full(
        &report.text,
        report.class_map.state().clone(),
        records,
        metadata,
        Vec::new(),
    )
    .unwrap_or_else(|| {
        crate::class_unit::ClassSourceMap::bind(&report.text, Vec::new()).unwrap_or_default()
    });
}

pub(crate) fn record_post_commit_conflict(
    plan: &ClassModificationPlan,
    report: &mut crate::class_unit::source_model::ClassSourceReport,
    conflict: &Conflict,
    budget: &Budget,
) {
    use jarde_reader::model::{Diagnostic, DiagnosticSeverity, ExecutionReport, TerminationReason};
    report.diagnostics.push(Diagnostic {
        code: "class_projection_conflict".to_owned(),
        severity: DiagnosticSeverity::Warning,
        message: format!("projection refused by the class modification plan: {conflict:?}"),
        provenance: Some(crate::class_unit::definition_provenance(&report.class)),
    });
    if !plan.committed().is_empty() && matches!(report.execution, ExecutionReport::Complete { .. })
    {
        report.execution = ExecutionReport::Partial {
            reason: TerminationReason::Unsupported {
                code: "independent_commit_kept".to_owned(),
            },
            usage: budget.usage(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_map::Origin;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, MemberKey, PhysicalClassLocation, PhysicalVariant,
        SnapshotId,
    };

    /// One physical definition, as a fixture would be read: the label is baked into the digest,
    /// so two labels are two distinct physical identities even with identical member names.
    fn definition(label: &str) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId(label.to_string()),
            },
            class_bytes: ClassBytesId {
                digest: Digest(format!("{label}-digest")),
                length: 7,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn method_id(owner: &PhysicalDefinitionId, name: &[u8]) -> PhysicalMethodId {
        PhysicalMethodId {
            owner: owner.clone(),
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        }
    }

    fn field_id(owner: &PhysicalDefinitionId, name: &[u8]) -> PhysicalMemberId {
        PhysicalMemberId {
            owner: owner.clone(),
            member: MemberKey::Field {
                name: JvmBytes(name.to_vec()),
                descriptor: JvmBytes(b"I".to_vec()),
            },
        }
    }

    fn anchor_of(definition: &PhysicalDefinitionId) -> MemberFamilyPhysicalAnchor {
        MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: definition.clone(),
        }
    }

    fn class_declaration(definition: &PhysicalDefinitionId) -> Declaration {
        Declaration::Class(definition.clone())
    }

    fn method_declaration(method: &PhysicalMethodId, index: u64) -> Slot {
        Slot::MethodDeclaration {
            id: method.clone(),
            index,
        }
    }

    fn method_body(method: &PhysicalMethodId, index: u64) -> Slot {
        Slot::MethodBody {
            id: method.clone(),
            index,
        }
    }

    fn field_declaration(field: &PhysicalMemberId, index: u64) -> Slot {
        Slot::FieldDeclaration {
            id: field.clone(),
            index,
        }
    }

    fn write(slot: Slot, payload: &str) -> Edit<String> {
        Edit::Write {
            slot,
            payload: payload.to_string(),
            compose: None,
            origins: Vec::new(),
        }
    }

    fn write_composed(slot: Slot, payload: &str, contract: CompositionContract) -> Edit<String> {
        Edit::Write {
            slot,
            payload: payload.to_string(),
            compose: Some(contract),
            origins: Vec::new(),
        }
    }

    fn hide(target: Declaration) -> Edit<String> {
        hide_as(target, HiddenRendering::Omitted)
    }

    fn hide_as(target: Declaration, rendering: HiddenRendering) -> Edit<String> {
        Edit::Hide {
            target,
            rendering,
            origins: Vec::new(),
        }
    }

    fn plan(
        channel: ProjectionKind,
        primary: Declaration,
        edits: Vec<Edit<String>>,
    ) -> CandidatePlan<String> {
        plan_with(channel, primary, edits, Vec::new())
    }

    fn plan_with(
        channel: ProjectionKind,
        primary: Declaration,
        edits: Vec<Edit<String>>,
        dependencies: Vec<Dependency>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            channel,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies,
            edits,
            placement: Placement::MemberSlots,
            require_closed_uses: false,
        }
    }

    /// A generic-channel candidate as the projection commits them: a positively closed use set
    /// behind an enforced closure gate.
    fn closed_generic_plan(
        channel: ProjectionKind,
        primary: Declaration,
        edits: Vec<Edit<String>>,
    ) -> CandidatePlan<String> {
        let mut candidate = plan(channel, primary, edits);
        candidate.uses = RelatedUses::Closed {
            scope: UseScope::RequestView,
            sites: Vec::new(),
        };
        candidate.require_closed_uses = true;
        candidate
    }

    /// One writer transaction, through the constructor the facade uses: `base_text` is the text
    /// the writer read, `edits` its paired spans over that text, `text` the text it assembled, and
    /// `derived` the origins it recorded in `text`'s own coordinates. A pair set that does not
    /// check out arrives as [`Placement::Rejected`], so the answer is whatever the ledger reports
    /// for the candidate — the retained reason included.
    #[allow(clippy::result_large_err)]
    fn commit_writer(
        ledger: &mut ClassModificationPlan,
        channel: ProjectionKind,
        primary: Declaration,
        base_text: &str,
        text: &str,
        edits: Vec<PairedSpan>,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> Result<CommittedCandidate<String>, Conflict> {
        let placement =
            ledger.paired_writer_placement(channel, base_text, text.to_string(), derived, edits);
        ledger.commit(CandidatePlan {
            placement,
            ..plan(channel, primary, Vec::new())
        })
    }

    fn paired(old: Range<usize>, new: Range<usize>) -> PairedSpan {
        PairedSpan { old, new }
    }

    fn replacement_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        old: Range<usize>,
        text: &str,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            placement: Placement::LocalReplacement {
                base,
                old,
                text: text.to_string(),
                derived,
            },
            ..plan(channel, primary, Vec::new())
        }
    }

    fn local_edit(
        old: Range<usize>,
        text: &str,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> LocalSourceEdit {
        LocalSourceEdit {
            old,
            text: text.to_string(),
            derived,
        }
    }

    fn local_edits_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        edits: Vec<LocalSourceEdit>,
    ) -> CandidatePlan<String> {
        carried_edits_plan(channel, primary, base, edits, Vec::new())
    }

    fn carried_edits_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        edits: Vec<LocalSourceEdit>,
        carried_derived: Vec<MemberFamilyDerivedProjection>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            placement: Placement::LocalReplacements {
                base,
                edits,
                carried_derived,
            },
            ..plan(channel, primary, Vec::new())
        }
    }

    fn derived_span(
        kind: MemberFamilyDerivedKind,
        start: usize,
        end: usize,
    ) -> MemberFamilyDerivedProjection {
        MemberFamilyDerivedProjection {
            kind,
            start,
            end,
            anchors: Vec::new(),
        }
    }

    fn insertion_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        offsets: Vec<usize>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            placement: Placement::OverrideAnnotations { base, offsets },
            ..plan(channel, primary, Vec::new())
        }
    }

    fn writer_replacements_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        edits: Vec<(Range<usize>, String)>,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            placement: Placement::WriterReplacements {
                base,
                edits,
                derived,
            },
            ..plan(channel, primary, Vec::new())
        }
    }

    #[test]
    fn a_second_write_to_one_slot_conflicts_and_leaves_the_ledger_unchanged() {
        let definition = definition("SameSlot");
        let method = method_id(&definition, b"run");
        let mut ledger = ClassModificationPlan::new();

        let first = ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                vec![write(method_body(&method, 0), "switch (...) { ... }")],
            ))
            .expect("the first write owns the empty slot");
        assert_eq!(first.receipt.id, CommitId(0));
        assert_eq!(first.receipt.written_slots, vec![method_body(&method, 0)]);

        let snapshot = ledger.committed().to_vec();
        let second = plan(
            ProjectionKind::StaticInitializer,
            class_declaration(&definition),
            vec![write(method_body(&method, 0), "<clinit> body")],
        );
        let error = ledger
            .commit(second)
            .expect_err("one slot has exactly one owner");
        assert_eq!(
            error,
            Conflict::SameSlotWrite {
                candidate: ProjectionKind::StaticInitializer,
                existing: CommitId(0),
                existing_channel: ProjectionKind::EnumSwitch,
                slot: method_body(&method, 0),
            }
        );
        assert_eq!(
            ledger.committed(),
            snapshot.as_slice(),
            "the failed commit did not touch the ledger"
        );
    }

    #[test]
    fn a_failed_candidate_leaves_an_independent_commit() {
        let definition = definition("IndependentCommit");
        let kept = method_id(&definition, b"kept");
        let other = method_id(&definition, b"other");
        let kept_slot = method_body(&kept, 0);
        let other_slot = method_body(&other, 0);
        let mut ledger = ClassModificationPlan::new();

        ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                Declaration::Method {
                    id: kept.clone(),
                    index: 0,
                },
                vec![write(kept_slot.clone(), "kept body")],
            ))
            .expect("the kept slot write commits");

        let error = ledger
            .commit(plan(
                ProjectionKind::StaticInitializer,
                Declaration::Method {
                    id: other.clone(),
                    index: 0,
                },
                vec![
                    write(other_slot.clone(), "other body"),
                    write(other_slot.clone(), "other body again"),
                ],
            ))
            .expect_err("the second candidate claims its own slot twice");
        assert_eq!(
            error,
            Conflict::DuplicateCandidateEdit {
                candidate: ProjectionKind::StaticInitializer,
                slot: other_slot.clone(),
            }
        );

        // MemberSlots never binds class text, so the ledger proof is the receipt, not text().
        assert!(ledger.text().is_none());
        let committed = ledger.committed();
        assert_eq!(committed.len(), 1);
        assert_eq!(committed[0].written_slots, vec![kept_slot]);
        assert!(
            committed
                .iter()
                .all(|receipt| !receipt.written_slots.iter().any(|slot| slot == &other_slot))
        );
    }

    #[test]
    fn hiding_a_written_method_conflicts_in_both_orders_across_both_slots() {
        let definition = definition("HideWrite");
        let method = method_id(&definition, b"run");
        let method_declaration_target = Declaration::Method {
            id: method.clone(),
            index: 0,
        };

        // Write first, hide second: both the body slot and the declaration slot refuse it.
        let mut written_first = ClassModificationPlan::new();
        written_first
            .commit(plan(
                ProjectionKind::EnumSwitch,
                method_declaration_target.clone(),
                vec![write(method_body(&method, 0), "recovered body")],
            ))
            .expect("the body write commits");
        let error = written_first
            .commit(plan(
                ProjectionKind::Bridge,
                method_declaration_target.clone(),
                vec![hide(method_declaration_target.clone())],
            ))
            .expect_err("the method's body slot is written");
        assert_eq!(
            error,
            Conflict::HideWrittenTarget {
                candidate: ProjectionKind::Bridge,
                existing: CommitId(0),
                existing_channel: ProjectionKind::EnumSwitch,
                target: method_declaration_target.clone(),
                slot: method_body(&method, 0),
            }
        );

        let mut declaration_first = ClassModificationPlan::new();
        declaration_first
            .commit(plan(
                ProjectionKind::MemberFamily,
                method_declaration_target.clone(),
                vec![write(method_declaration(&method, 0), "void run();")],
            ))
            .expect("the declaration write commits");
        let error = declaration_first
            .commit(plan(
                ProjectionKind::Bridge,
                method_declaration_target.clone(),
                vec![hide(method_declaration_target.clone())],
            ))
            .expect_err("the method's declaration slot is written");
        assert_eq!(
            error,
            Conflict::HideWrittenTarget {
                candidate: ProjectionKind::Bridge,
                existing: CommitId(0),
                existing_channel: ProjectionKind::MemberFamily,
                target: method_declaration_target.clone(),
                slot: method_declaration(&method, 0),
            }
        );

        // Hide first, write second: the hidden owner refuses both slots of its method.
        let mut hidden_first = ClassModificationPlan::new();
        hidden_first
            .commit(plan(
                ProjectionKind::Bridge,
                method_declaration_target.clone(),
                vec![hide(method_declaration_target.clone())],
            ))
            .expect("the hide commits");
        for slot in [method_body(&method, 0), method_declaration(&method, 0)] {
            let error = hidden_first
                .commit(plan(
                    ProjectionKind::EnumSwitch,
                    method_declaration_target.clone(),
                    vec![write(slot.clone(), "nope")],
                ))
                .expect_err("the method is hidden");
            assert_eq!(
                error,
                Conflict::WriteHiddenTarget {
                    candidate: ProjectionKind::EnumSwitch,
                    existing: CommitId(0),
                    existing_channel: ProjectionKind::Bridge,
                    target: method_declaration_target.clone(),
                    slot,
                }
            );
        }
    }

    #[test]
    fn a_second_hide_of_one_target_is_refused_even_with_the_same_rendering() {
        let child = definition("SharedHide$Inner");
        let definition = definition("SharedHide");
        let field = field_id(&definition, b"$assertionsDisabled");
        let method = method_id(&definition, b"run");
        let mut ledger = ClassModificationPlan::new();

        let field_target = Declaration::Field {
            id: field.clone(),
            index: 2,
        };
        ledger
            .commit(plan(
                ProjectionKind::AssertStatement,
                class_declaration(&definition),
                vec![hide(field_target.clone())],
            ))
            .expect("the field hide commits");
        for rendering in [HiddenRendering::Omitted, HiddenRendering::ProofComment] {
            let error = ledger
                .commit(plan(
                    ProjectionKind::MemberFold,
                    class_declaration(&definition),
                    vec![hide_as(field_target.clone(), rendering)],
                ))
                .expect_err("the field is already hidden");
            assert_eq!(
                error,
                Conflict::SharedHide {
                    candidate: ProjectionKind::MemberFold,
                    existing: CommitId(0),
                    existing_channel: ProjectionKind::AssertStatement,
                    target: field_target.clone(),
                }
            );
        }

        let method_target = Declaration::Method {
            id: method.clone(),
            index: 3,
        };
        ledger
            .commit(plan(
                ProjectionKind::MemberFamily,
                class_declaration(&definition),
                vec![hide(method_target.clone())],
            ))
            .expect("the method hide commits");
        let error = ledger
            .commit(plan(
                ProjectionKind::DirectOverride,
                class_declaration(&definition),
                vec![hide(method_target.clone())],
            ))
            .expect_err("the method is already hidden");
        assert!(matches!(error, Conflict::SharedHide { .. }));

        let child_target = Declaration::Child(child.clone());
        ledger
            .commit(plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                vec![hide(child_target.clone())],
            ))
            .expect("the child hide commits");
        let error = ledger
            .commit(plan(
                ProjectionKind::NestedAnnotation,
                class_declaration(&definition),
                vec![hide(child_target)],
            ))
            .expect_err("the child is already hidden");
        assert!(matches!(error, Conflict::SharedHide { .. }));
    }

    #[test]
    fn a_child_hide_and_its_unit_slots_conflict_in_both_directions() {
        let child = definition("ChildUnit$Inner");
        let definition = definition("ChildUnit");
        let child_target = Declaration::Child(child.clone());

        // Write the child's placement first; hiding the child then reports the scope conflict.
        let mut placed_first = ClassModificationPlan::new();
        placed_first
            .commit(plan(
                ProjectionKind::MemberFamily,
                class_declaration(&definition),
                vec![write(
                    Slot::ChildPlacement(child.clone()),
                    "class Inner { ... }",
                )],
            ))
            .expect("the child placement commits");
        let error = placed_first
            .commit(plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                vec![hide(child_target.clone())],
            ))
            .expect_err("the child has a committed placement");
        assert_eq!(
            error,
            Conflict::ChildScopeConflict {
                candidate: ProjectionKind::NestedEnum,
                existing: CommitId(0),
                existing_channel: ProjectionKind::MemberFamily,
                child: child.clone(),
            }
        );

        // Hide the child first; its unit-form and field-order slots then refuse writes.
        for slot in [
            Slot::UnitForm(child.clone()),
            Slot::FieldOrder(child.clone()),
            Slot::ChildPlacement(child.clone()),
        ] {
            let mut hidden_first = ClassModificationPlan::new();
            hidden_first
                .commit(plan(
                    ProjectionKind::NestedAnnotation,
                    class_declaration(&definition),
                    vec![hide(child_target.clone())],
                ))
                .expect("the child hide commits");
            let error = hidden_first
                .commit(plan(
                    ProjectionKind::MemberFold,
                    class_declaration(&definition),
                    vec![write(slot.clone(), "nope")],
                ))
                .expect_err("the child is hidden");
            assert_eq!(
                error,
                Conflict::ChildScopeConflict {
                    candidate: ProjectionKind::MemberFold,
                    existing: CommitId(0),
                    existing_channel: ProjectionKind::NestedAnnotation,
                    child: child.clone(),
                },
                "the hidden child also blocks {slot:?}"
            );
        }
    }

    #[test]
    fn identical_names_on_distinct_physical_identities_never_collide() {
        // Two definitions, the same binary name, the same method and field names.
        let left = definition("TwinLeft");
        let right = definition("TwinRight");
        let left_method = method_id(&left, b"run");
        let right_method = method_id(&right, b"run");
        assert_eq!(left_method.name, right_method.name);
        assert_ne!(left_method, right_method);
        // A second, identically-named pair per twin carries the hide demonstration, so no
        // ledger carries both a hide and a body write for one physical method.
        let left_hidden = method_id(&left, b"go");
        let right_hidden = method_id(&right, b"go");
        assert_eq!(left_hidden.name, right_hidden.name);
        assert_ne!(left_hidden, right_hidden);
        let left_field = field_id(&left, b"count");
        let right_field = field_id(&right, b"count");

        let mut ledger = ClassModificationPlan::new();
        ledger
            .commit(plan(
                ProjectionKind::Bridge,
                Declaration::Method {
                    id: left_hidden.clone(),
                    index: 0,
                },
                vec![hide(Declaration::Method {
                    id: left_hidden.clone(),
                    index: 0,
                })],
            ))
            .expect("hiding the left method commits");
        ledger
            .commit(plan(
                ProjectionKind::DoubleBrace,
                Declaration::Method {
                    id: right_hidden.clone(),
                    index: 0,
                },
                vec![hide(Declaration::Method {
                    id: right_hidden.clone(),
                    index: 0,
                })],
            ))
            .expect("hiding the identically-named right method does not collide");
        ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&left),
                vec![write(method_body(&left_method, 0), "left body")],
            ))
            .expect("the left method's body commits");
        ledger
            .commit(plan(
                ProjectionKind::StaticInitializer,
                class_declaration(&right),
                vec![write(method_body(&right_method, 0), "right body")],
            ))
            .expect("the right method's body does not collide");
        ledger
            .commit(plan(
                ProjectionKind::DeclarationPair,
                class_declaration(&left),
                vec![write(field_declaration(&left_field, 0), "int count;")],
            ))
            .expect("the left field commits");
        ledger
            .commit(plan(
                ProjectionKind::IntegerConstantNames,
                class_declaration(&right),
                vec![write(field_declaration(&right_field, 0), "int count;")],
            ))
            .expect("the right field does not collide");
        assert_eq!(ledger.committed().len(), 6);

        // One physical identity named with two different table indices is still one owner.
        let mut one_identity = ClassModificationPlan::new();
        one_identity
            .commit(plan(
                ProjectionKind::EnumSwitch,
                Declaration::Method {
                    id: left_method.clone(),
                    index: 0,
                },
                vec![write(method_declaration(&left_method, 0), "void run();")],
            ))
            .expect("the declaration commits at index 0");
        let error = one_identity
            .commit(plan(
                ProjectionKind::DoubleBrace,
                Declaration::Method {
                    id: left_method.clone(),
                    index: 7,
                },
                vec![write(method_declaration(&left_method, 7), "void run();")],
            ))
            .expect_err("the same physical member is one owner, whatever index it carries");
        assert!(matches!(error, Conflict::SameSlotWrite { .. }));
    }

    #[test]
    fn a_committed_dependency_breaks_when_another_candidate_violates_it() {
        let definition = definition("Deps");
        let method = method_id(&definition, b"get");
        let slot = method_body(&method, 0);
        let method_target = Declaration::Method {
            id: method.clone(),
            index: 0,
        };

        // A committed visibility dependency refuses a later hide of that declaration.
        let mut visible = ClassModificationPlan::new();
        visible
            .commit(CandidatePlan {
                dependencies: vec![Dependency::SourceDeclarationVisible(method_target.clone())],
                ..closed_generic_plan(
                    ProjectionKind::GenericCallComponent,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect("the dependent candidate commits");
        let error = visible
            .commit(plan(
                ProjectionKind::Bridge,
                class_declaration(&definition),
                vec![hide(method_target.clone())],
            ))
            .expect_err("the declaration must stay visible");
        assert_eq!(
            error,
            Conflict::BrokenDependency {
                candidate: ProjectionKind::Bridge,
                existing: CommitId(0),
                existing_channel: ProjectionKind::GenericCallComponent,
                dependency: Dependency::SourceDeclarationVisible(method_target.clone()),
            }
        );

        // A committed spelling dependency refuses a later write of that slot.
        let mut preserved = ClassModificationPlan::new();
        preserved
            .commit(plan_with(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                Vec::new(),
                vec![Dependency::SourceSpellingPreserved(slot.clone())],
            ))
            .expect("the dependent candidate commits");
        let error = preserved
            .commit(plan(
                ProjectionKind::StaticInitializer,
                class_declaration(&definition),
                vec![write(slot.clone(), "other body")],
            ))
            .expect_err("the spelling must stay preserved");
        assert_eq!(
            error,
            Conflict::BrokenDependency {
                candidate: ProjectionKind::StaticInitializer,
                existing: CommitId(0),
                existing_channel: ProjectionKind::EnumSwitch,
                dependency: Dependency::SourceSpellingPreserved(slot),
            }
        );

        // A physical fact is freely shareable: it never blocks another candidate's claims.
        let mut shareable = ClassModificationPlan::new();
        shareable
            .commit(plan_with(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                Vec::new(),
                vec![Dependency::PhysicalFact(definition.clone())],
            ))
            .expect("the physical fact commits");
        shareable
            .commit(plan(
                ProjectionKind::MemberFold,
                class_declaration(&definition),
                vec![hide(Declaration::Child(definition.clone()))],
            ))
            .expect("a physical fact is read-only and never blocks a claim");
    }

    #[test]
    fn require_closed_uses_gates_incomplete_closures_only() {
        let definition = definition("UseClosure");
        let mut ledger = ClassModificationPlan::new();

        let mut gated = plan(
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            Vec::new(),
        );
        gated.require_closed_uses = true;
        gated.uses = RelatedUses::Incomplete {
            scope: UseScope::RequestView,
            observed: Vec::new(),
            reason: "call census unfinished".to_string(),
        };
        let error = ledger
            .commit(gated)
            .expect_err("the candidate demanded a closed use set");
        assert_eq!(
            error,
            Conflict::IncompleteUseClosure {
                candidate: ProjectionKind::EnumSwitch,
                reason: "call census unfinished".to_string(),
            }
        );

        // The bridge regeneration contract states no closure claim, so the gate passes it.
        let mut bridge = plan(
            ProjectionKind::Bridge,
            class_declaration(&definition),
            Vec::new(),
        );
        bridge.require_closed_uses = true;
        bridge.uses = RelatedUses::BridgeRegenerationContract;
        ledger
            .commit(bridge)
            .expect("the bridge contract is not an incomplete claim");

        // Without the gate an incomplete record is data, not a refusal.
        let mut open = plan(
            ProjectionKind::LambdaCompanion,
            class_declaration(&definition),
            Vec::new(),
        );
        open.uses = RelatedUses::Incomplete {
            scope: UseScope::CurrentClass(definition.clone()),
            observed: Vec::new(),
            reason: "recorded as data".to_string(),
        };
        ledger.commit(open).expect("the closure gate is opt-in");
    }

    #[test]
    fn checked_compositions_compose_over_the_matching_owned_slot() {
        let definition = definition("Compose");
        let field = field_id(&definition, b"value");
        let method = method_id(&definition, b"get");

        // FieldInitializerAppend composes onto an accepted FieldDeclaration — and moves the
        // slot's ownership to the composer.
        let mut fields = ClassModificationPlan::new();
        fields
            .commit(plan(
                ProjectionKind::DeclarationPair,
                class_declaration(&definition),
                vec![write(field_declaration(&field, 0), "int value;")],
            ))
            .expect("the declaration commits");
        let composed = fields
            .commit(plan(
                ProjectionKind::IntegerConstantNames,
                class_declaration(&definition),
                vec![write_composed(
                    field_declaration(&field, 0),
                    "int value = 7;",
                    CompositionContract::FieldInitializerAppend,
                )],
            ))
            .expect("the append composes onto the accepted declaration");
        assert_eq!(composed.receipt.id, CommitId(1));
        let error = fields
            .commit(plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                vec![write(field_declaration(&field, 0), "int value;")],
            ))
            .expect_err("the slot now answers to the composer");
        assert_eq!(
            error,
            Conflict::SameSlotWrite {
                candidate: ProjectionKind::DoubleBrace,
                existing: CommitId(1),
                existing_channel: ProjectionKind::IntegerConstantNames,
                slot: field_declaration(&field, 0),
            }
        );

        // DeclaredBodyOverDeclaration replays a declared body over the declaration-only body a
        // generic projection channel left behind — and only over that channel's slot.
        let mut bodies = ClassModificationPlan::new();
        bodies
            .commit(closed_generic_plan(
                ProjectionKind::GenericCallComponent,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write(method_body(&method, 0), "// jarde: declaration only")],
            ))
            .expect("the declaration-only body commits");
        bodies
            .commit(plan(
                ProjectionKind::DirectOverride,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write_composed(
                    method_body(&method, 0),
                    "declared body",
                    CompositionContract::DeclaredBodyOverDeclaration,
                )],
            ))
            .expect("the declared body composes over the declaration-only result");

        // FoldRespellEmission re-spells an accepted member emission inside a family fold.
        let mut folds = ClassModificationPlan::new();
        folds
            .commit(plan(
                ProjectionKind::MemberFamily,
                class_declaration(&definition),
                vec![write(method_declaration(&method, 0), "int get();")],
            ))
            .expect("the member emission commits");
        folds
            .commit(plan(
                ProjectionKind::MemberFold,
                class_declaration(&definition),
                vec![write_composed(
                    method_declaration(&method, 0),
                    "int get(); // respelled",
                    CompositionContract::FoldRespellEmission,
                )],
            ))
            .expect("the fold re-spells the accepted emission");

        // BaselineFallbackSelection replaces a unit's baseline presentation.
        let mut fallbacks = ClassModificationPlan::new();
        fallbacks
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                vec![write(Slot::UnitForm(definition.clone()), "baseline form")],
            ))
            .expect("the baseline presentation commits");
        fallbacks
            .commit(plan(
                ProjectionKind::PoolSpelledFallback,
                class_declaration(&definition),
                vec![write_composed(
                    Slot::UnitForm(definition.clone()),
                    "pool-spelled form",
                    CompositionContract::BaselineFallbackSelection,
                )],
            ))
            .expect("the fallback replaces the baseline presentation");

        // A contract paired with the wrong slot kind is no composition at all.
        let mut mismatched = ClassModificationPlan::new();
        mismatched
            .commit(plan(
                ProjectionKind::EnumSwitch,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write(method_body(&method, 0), "body")],
            ))
            .expect("the body commits");
        let error = mismatched
            .commit(plan(
                ProjectionKind::DoubleBrace,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write_composed(
                    method_body(&method, 0),
                    "nope",
                    CompositionContract::FieldInitializerAppend,
                )],
            ))
            .expect_err("an initializer append never composes over a body slot");
        assert!(matches!(error, Conflict::SameSlotWrite { .. }));
    }

    #[test]
    fn generic_channels_commit_only_on_a_required_closed_use_set() {
        let definition = definition("GenericClosure");
        let mut ledger = ClassModificationPlan::new();

        // No affected uses is not a closure: a generic component rewrote declarations whose
        // use sites decide its meaning, so an empty claim is an unproven closure.
        for channel in [
            ProjectionKind::GenericCallComponent,
            ProjectionKind::DeclaredGenericTypes,
        ] {
            let error = ledger
                .commit(plan(channel, class_declaration(&definition), Vec::new()))
                .expect_err("NoAffectedUses is not a closed use set");
            assert_eq!(
                error,
                Conflict::IncompleteUseClosure {
                    candidate: channel,
                    reason: "the generic projection stated no closed use set".to_owned(),
                }
            );

            // An unproven closure is refused by its own reason even when the gate is on.
            let mut incomplete = plan(channel, class_declaration(&definition), Vec::new());
            incomplete.require_closed_uses = true;
            incomplete.uses = RelatedUses::Incomplete {
                scope: UseScope::CurrentClass(definition.clone()),
                observed: Vec::new(),
                reason: "call census unfinished".to_owned(),
            };
            let error = ledger
                .commit(incomplete)
                .expect_err("an unproven closure never commits");
            assert_eq!(
                error,
                Conflict::IncompleteUseClosure {
                    candidate: channel,
                    reason: "call census unfinished".to_owned(),
                }
            );

            // Leaving the gate off is itself the refusal: the channel owns the closure, so the
            // ledger never accepts an unenforced one.
            let mut unenforced = plan(channel, class_declaration(&definition), Vec::new());
            unenforced.uses = RelatedUses::Closed {
                scope: UseScope::CurrentClass(definition.clone()),
                sites: Vec::new(),
            };
            let error = ledger
                .commit(unenforced)
                .expect_err("a generic channel must enforce its own closure gate");
            assert_eq!(
                error,
                Conflict::IncompleteUseClosure {
                    candidate: channel,
                    reason: "the generic projection did not require a closed use set".to_owned(),
                }
            );
        }
        assert!(
            ledger.committed().is_empty(),
            "every refused candidate left the ledger empty"
        );

        // The bridge contract is not a generic-channel claim and stays outside this gate.
        let mut bridge = plan(
            ProjectionKind::Bridge,
            class_declaration(&definition),
            Vec::new(),
        );
        bridge.require_closed_uses = true;
        bridge.uses = RelatedUses::BridgeRegenerationContract;
        ledger
            .commit(bridge)
            .expect("the bridge contract does not claim closure");
    }

    #[test]
    fn declared_bodies_replay_only_over_generic_declaration_only_results() {
        let definition = definition("ReplayOver");
        let method = method_id(&definition, b"pick");
        let body = method_body(&method, 0);
        #[allow(clippy::result_large_err)]
        let replay = |ledger: &mut ClassModificationPlan| {
            ledger.commit(plan(
                ProjectionKind::MemberFold,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write_composed(
                    body.clone(),
                    "replayed body",
                    CompositionContract::DeclaredBodyOverDeclaration,
                )],
            ))
        };

        // Both generic channels own the declaration-only placeholder a replay may overwrite.
        for channel in [
            ProjectionKind::GenericCallComponent,
            ProjectionKind::DeclaredGenericTypes,
        ] {
            let mut ledger = ClassModificationPlan::new();
            ledger
                .commit(closed_generic_plan(
                    channel,
                    Declaration::Method {
                        id: method.clone(),
                        index: 0,
                    },
                    vec![write(body.clone(), "// jarde: declaration only")],
                ))
                .expect("the declaration-only body commits");
            let replayed = replay(&mut ledger)
                .expect("a declared body replays over the generic declaration-only result");
            assert_eq!(replayed.receipt.id, CommitId(1));
        }

        // A body another channel recovered is that channel's own recovery decision; a
        // declared replay is a plain write there and answers to the owner.
        for channel in [
            ProjectionKind::AssertStatement,
            ProjectionKind::ArrayConstructorHelper,
            ProjectionKind::MemberFamily,
        ] {
            let mut ledger = ClassModificationPlan::new();
            ledger
                .commit(plan(
                    channel,
                    Declaration::Method {
                        id: method.clone(),
                        index: 0,
                    },
                    vec![write(body.clone(), "recovered body")],
                ))
                .expect("the recovered body commits");
            let error = replay(&mut ledger)
                .expect_err("a declared replay never composes over a recovered body");
            assert_eq!(
                error,
                Conflict::SameSlotWrite {
                    candidate: ProjectionKind::MemberFold,
                    existing: CommitId(0),
                    existing_channel: channel,
                    slot: body.clone(),
                }
            );
        }
    }

    #[test]
    fn compositions_never_confer_a_hide() {
        let definition = definition("ComposeHide");
        let field = field_id(&definition, b"value");
        let slot = field_declaration(&field, 0);
        let target = Declaration::Field {
            id: field.clone(),
            index: 0,
        };

        // A hidden target refuses a composing write exactly like a plain one.
        let mut hidden = ClassModificationPlan::new();
        hidden
            .commit(plan(
                ProjectionKind::AssertStatement,
                class_declaration(&definition),
                vec![hide(target.clone())],
            ))
            .expect("the hide commits");
        let error = hidden
            .commit(plan(
                ProjectionKind::IntegerConstantNames,
                class_declaration(&definition),
                vec![write_composed(
                    slot.clone(),
                    "int value = 7;",
                    CompositionContract::FieldInitializerAppend,
                )],
            ))
            .expect_err("a composition is not a pass around a hide");
        assert_eq!(
            error,
            Conflict::WriteHiddenTarget {
                candidate: ProjectionKind::IntegerConstantNames,
                existing: CommitId(0),
                existing_channel: ProjectionKind::AssertStatement,
                target: target.clone(),
                slot: slot.clone(),
            }
        );

        // And a successful composition still leaves the declaration hideable by nobody else.
        let mut composed = ClassModificationPlan::new();
        composed
            .commit(plan(
                ProjectionKind::DeclarationPair,
                class_declaration(&definition),
                vec![write(slot.clone(), "int value;")],
            ))
            .expect("the declaration commits");
        composed
            .commit(plan(
                ProjectionKind::IntegerConstantNames,
                class_declaration(&definition),
                vec![write_composed(
                    slot.clone(),
                    "int value = 7;",
                    CompositionContract::FieldInitializerAppend,
                )],
            ))
            .expect("the append composes");
        let error = composed
            .commit(plan(
                ProjectionKind::MemberFold,
                class_declaration(&definition),
                vec![hide(target.clone())],
            ))
            .expect_err("the composed declaration is still a written target");
        assert_eq!(
            error,
            Conflict::HideWrittenTarget {
                candidate: ProjectionKind::MemberFold,
                existing: CommitId(0),
                existing_channel: ProjectionKind::DeclarationPair,
                target,
                slot,
            }
        );
    }

    #[test]
    fn a_revision_with_another_digest_but_the_same_length_is_stale() {
        let definition = definition("StaleDigest");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("class T {}");
        let stale = TextRevision::for_text(bound.generation, "class U {}");
        assert_eq!(
            stale.byte_len, bound.byte_len,
            "same length by construction"
        );
        assert_ne!(
            stale.digest, bound.digest,
            "different bytes, different digest"
        );

        let error = ledger
            .commit(CandidatePlan {
                placement: Placement::WriterReplacements {
                    base: stale,
                    edits: Vec::new(),
                    derived: Vec::new(),
                },
                ..plan(
                    ProjectionKind::EnumSwitch,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect_err("the candidate's base text is not the bound text");
        assert_eq!(
            error,
            Conflict::StaleTextRevision {
                candidate: ProjectionKind::EnumSwitch,
                expected: bound,
                actual: stale,
            }
        );
    }

    #[test]
    fn a_revision_from_an_older_generation_is_stale_even_with_identical_bytes() {
        let definition = definition("StaleGeneration");
        let mut ledger = ClassModificationPlan::new();
        let first = ledger.bind_text("class T {}");
        let rebound = ledger.bind_text("class T {}");
        assert_ne!(first, rebound, "same bytes, but a new generation");

        let error = ledger
            .commit(CandidatePlan {
                placement: Placement::WriterReplacements {
                    base: first,
                    edits: Vec::new(),
                    derived: Vec::new(),
                },
                ..plan(
                    ProjectionKind::DoubleBrace,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect_err("the candidate names the superseded generation");
        assert!(matches!(
            error,
            Conflict::StaleTextRevision {
                expected,
                ..
            } if expected == rebound
        ));
    }

    #[test]
    fn member_slots_commit_without_text_and_a_text_placement_refuses_until_bound() {
        let definition = definition("Unbound");
        let mut ledger = ClassModificationPlan::new();

        ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                Vec::new(),
            ))
            .expect("member slots precede any text");
        assert_eq!(ledger.text(), None);

        let error = ledger
            .commit(CandidatePlan {
                placement: Placement::WriterReplacements {
                    base: TextRevision::for_text(0, ""),
                    edits: Vec::new(),
                    derived: Vec::new(),
                },
                ..plan(
                    ProjectionKind::StaticInitializer,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect_err("no text is bound yet");
        assert_eq!(
            error,
            Conflict::TextNotBound {
                candidate: ProjectionKind::StaticInitializer,
            }
        );
    }

    #[test]
    fn a_writers_paired_ranges_must_be_in_bounds_and_on_char_boundaries() {
        let definition = definition("ByteRanges");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("class T {}");

        // A paired span's `old` range names bytes of the bound base text, whatever the writer
        // assembled: it cannot reach past those ten bytes.
        let error = commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "class T {}",
            "class T { int i; }",
            vec![paired(8..16, 8..18)],
            Vec::new(),
        )
        .expect_err("the base range runs past the base text");
        assert_eq!(
            error,
            Conflict::InvalidByteRange {
                candidate: ProjectionKind::EnumSwitch,
                start: 8,
                end: 16,
                text_len: 10,
            }
        );

        let error = commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "class T {}",
            "class T {}",
            vec![paired(
                Range { start: 5, end: 2 },
                Range { start: 5, end: 2 },
            )],
            Vec::new(),
        )
        .expect_err("the range is reversed");
        assert_eq!(
            error,
            Conflict::InvalidByteRange {
                candidate: ProjectionKind::EnumSwitch,
                start: 5,
                end: 2,
                text_len: 10,
            }
        );

        // "a😀b": 'a' at 0, the 4-byte emoji at 1..5, 'b' at 5 — byte 3 cuts the emoji.
        let mut supplementary = ClassModificationPlan::new();
        supplementary.bind_text("a😀b");
        let error = commit_writer(
            &mut supplementary,
            ProjectionKind::DoubleBrace,
            class_declaration(&definition),
            "a😀b",
            "a😀b",
            vec![paired(3..4, 3..4)],
            Vec::new(),
        )
        .expect_err("byte 3 is inside a supplementary character");
        assert_eq!(
            error,
            Conflict::InvalidByteRange {
                candidate: ProjectionKind::DoubleBrace,
                start: 3,
                end: 4,
                text_len: 6,
            }
        );
    }

    #[test]
    fn a_writers_own_paired_spans_may_not_overlap() {
        let definition = definition("Overlap");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("0123456789");

        let cases = [
            // Two non-empty base ranges that overlap in their interiors.
            (vec![paired(0..4, 0..4), paired(2..6, 2..6)], (0..4, 2..6)),
            // Two zero-length insertions at one offset.
            (vec![paired(4..4, 4..4), paired(4..4, 4..4)], (4..4, 4..4)),
            // A zero-length insertion strictly inside a replaced range.
            (vec![paired(0..8, 0..8), paired(3..3, 3..3)], (0..8, 3..3)),
        ];
        for (edits, (first, second)) in cases {
            let error = commit_writer(
                &mut ledger,
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                "0123456789",
                "0123456789",
                edits,
                Vec::new(),
            )
            .expect_err("the writer's own edits collide");
            assert_eq!(
                error,
                Conflict::OverlappingTextEdit {
                    candidate: ProjectionKind::EnumSwitch,
                    first,
                    second,
                }
            );
        }
    }

    #[test]
    fn adjacent_ranges_and_endpoint_insertions_are_legal() {
        let definition = definition("Adjacent");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("abcdefgh");

        let committed = commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "abcdefgh",
            "WWWWXXXX",
            vec![paired(0..4, 0..4), paired(4..8, 4..8)],
            Vec::new(),
        )
        .expect("adjacent ranges apply cleanly");
        assert_eq!(committed.new_text.as_deref(), Some("WWWWXXXX"));

        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("abcdefgh");
        let committed = commit_writer(
            &mut ledger,
            ProjectionKind::DoubleBrace,
            class_declaration(&definition),
            "abcdefgh",
            "ABCD++efgh",
            vec![paired(0..4, 0..4), paired(4..4, 4..6)],
            Vec::new(),
        )
        .expect("an insertion at the replacement's end is ordered, not conflicting");
        assert_eq!(committed.new_text.as_deref(), Some("ABCD++efgh"));
    }

    #[test]
    fn a_writer_may_not_mutate_bytes_outside_its_paired_spans() {
        let definition = definition("Tampered");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("Hello, world!");

        let error = commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            "Hello, world!",
            "Hello? WORLD!",
            vec![paired(7..12, 7..12)],
            Vec::new(),
        )
        .expect_err("the leading gap was tampered with");
        assert_eq!(
            error,
            Conflict::NonVerbatimAssemblyGap {
                candidate: ProjectionKind::MemberFold,
                gap_old: 0..7,
                gap_new: 0..7,
            }
        );
    }

    #[test]
    fn an_honest_writer_is_accepted_verbatim() {
        let definition = definition("Honest");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("Hello, world!");

        let committed = commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            "Hello, world!",
            "Hello, WORLD!!",
            vec![paired(7..12, 7..13)],
            Vec::new(),
        )
        .expect("every gap is byte-for-byte verbatim");
        assert_eq!(committed.new_text.as_deref(), Some("Hello, WORLD!!"));
        assert_eq!(ledger.text(), Some("Hello, WORLD!!"));
        let receipt = &ledger.committed()[0];
        assert_eq!(
            receipt
                .text_revision_after
                .map(|revision| revision.byte_len),
            Some(14)
        );
    }

    #[test]
    fn a_writer_accepts_its_spans_out_of_order_and_keeps_a_final_zero_width_origin() {
        let definition = definition("OutOfOrder");
        let mut ledger = ClassModificationPlan::new();
        // 'a' at 0..1, the 4-byte emoji at 1..5, 'b' at 5..6.
        ledger.bind_text("a😀b");

        // The spans arrive in the reverse of the order they hold in the bound text, and each
        // replacement it states changes width, so the assembled text is only reachable by
        // reading the spans in `old` order.
        let committed = commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "a😀b",
            "α😀😀",
            vec![paired(5..6, 6..10), paired(0..1, 0..2)],
            vec![
                derived_span(MemberFamilyDerivedKind::HiddenCaptureWrite, 6, 10),
                derived_span(MemberFamilyDerivedKind::MemberGenericSignature, 10, 10),
            ],
        )
        .expect("the order the edit list states its spans in carries no meaning");
        let expected = "α😀😀";
        assert_eq!(committed.new_text.as_deref(), Some(expected));
        assert_eq!(ledger.text(), Some(expected));
        assert_eq!(
            committed.placed_derived,
            vec![
                derived_span(MemberFamilyDerivedKind::HiddenCaptureWrite, 6, 10),
                derived_span(MemberFamilyDerivedKind::MemberGenericSignature, 10, 10),
            ],
            "the vector keeps the writer's own order, and a zero-width final origin is legal"
        );
        assert_eq!(&expected[6..10], "😀");
        assert_eq!(
            committed
                .receipt
                .text_revision_after
                .map(|revision| (revision.generation, revision.byte_len)),
            Some((1, 10)),
            "one commit advances one revision"
        );
    }

    #[test]
    fn a_paired_writer_placement_states_the_text_as_the_replacements_it_is() {
        let definition = definition("PairedWriter");
        let mut ledger = ClassModificationPlan::new();
        // 'a' at 0..1, the 4-byte emoji at 1..5, 'b' at 5..6.
        let placement = ledger.paired_writer_placement(
            ProjectionKind::EnumSwitch,
            "a😀b",
            "α😀😀".to_string(),
            vec![derived_span(
                MemberFamilyDerivedKind::HiddenCaptureWrite,
                6,
                10,
            )],
            vec![paired(5..6, 6..10), paired(0..1, 0..2)],
        );
        let bound = ledger
            .text_revision()
            .expect("the constructor bound the base text");
        assert_eq!(
            placement,
            Placement::WriterReplacements {
                base: bound,
                edits: vec![(0..1, "α".to_string()), (5..6, "😀".to_string())],
                derived: vec![derived_span(
                    MemberFamilyDerivedKind::HiddenCaptureWrite,
                    6,
                    10
                )],
            },
            "the replacements are read off the assembled text in `old` order, whatever order \
             the spans arrived in"
        );

        let committed = ledger
            .commit(CandidatePlan {
                placement,
                ..plan(
                    ProjectionKind::EnumSwitch,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect("every gap is verbatim");
        assert_eq!(committed.new_text.as_deref(), Some("α😀😀"));
        assert_eq!(ledger.text(), Some("α😀😀"));
    }

    #[test]
    fn a_paired_writer_placement_reads_the_bytes_the_ledger_holds() {
        let definition = definition("PairedWriterBound");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("Hello, world!");

        // The caller reports bytes other than the bound ones. The spans are read against the text
        // the ledger holds, exactly as the pair check reads them, and re-binding changes nothing.
        let placement = ledger.paired_writer_placement(
            ProjectionKind::MemberFold,
            "Hello, WORLD?",
            "Hello, WORLD!!".to_string(),
            Vec::new(),
            vec![paired(7..12, 7..13)],
        );
        assert_eq!(
            placement,
            Placement::WriterReplacements {
                base: bound,
                edits: vec![(7..12, "WORLD!".to_string())],
                derived: Vec::new(),
            }
        );
        let committed = ledger
            .commit(CandidatePlan {
                placement,
                ..plan(
                    ProjectionKind::MemberFold,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect("the gaps are verbatim against the bound text");
        assert_eq!(committed.new_text.as_deref(), Some("Hello, WORLD!!"));
        assert_eq!(ledger.text(), Some("Hello, WORLD!!"));
    }

    #[test]
    fn a_paired_writer_placement_keeps_the_conflict_it_refused_the_input_with() {
        let definition = definition("PairedWriterFallback");
        let method = method_id(&definition, b"run");

        let cases: [(Vec<PairedSpan>, &str, Conflict); 2] = [
            (
                vec![paired(0..4, 0..4), paired(2..6, 2..6)],
                "XXXXXXXX",
                Conflict::OverlappingTextEdit {
                    candidate: ProjectionKind::MemberFold,
                    first: 0..4,
                    second: 2..6,
                },
            ),
            (
                Vec::new(),
                "abcdefgX",
                Conflict::NonVerbatimAssemblyGap {
                    candidate: ProjectionKind::MemberFold,
                    gap_old: 0..8,
                    gap_new: 0..8,
                },
            ),
        ];
        for (spans, text, expected) in cases {
            let mut ledger = ClassModificationPlan::new();
            let bound = ledger.bind_text("abcdefgh");
            let placement = ledger.paired_writer_placement(
                ProjectionKind::MemberFold,
                "abcdefgh",
                text.to_string(),
                Vec::new(),
                spans.clone(),
            );
            assert_eq!(
                placement,
                Placement::Rejected {
                    base: bound,
                    conflict: Box::new(expected.clone()),
                },
                "an input that does not check out carries the diagnostic it was refused with"
            );
            let refused = ledger
                .commit(CandidatePlan {
                    placement,
                    ..plan(
                        ProjectionKind::MemberFold,
                        class_declaration(&definition),
                        Vec::new(),
                    )
                })
                .expect_err("the input is not canonical");
            assert_eq!(refused, expected);
            assert_eq!(ledger.text(), Some("abcdefgh"), "no byte was placed");
            assert_eq!(ledger.text_revision(), Some(bound));
            assert!(ledger.committed().is_empty(), "no refusal leaves a receipt");
        }

        // The placement conflict never outranks the claims the ledger checks ahead of the text.
        let mut owned = ClassModificationPlan::new();
        owned.bind_text("abcdefgh");
        owned
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                vec![write(method_body(&method, 0), "first")],
            ))
            .expect("the first write owns the slot");
        let placement = owned.paired_writer_placement(
            ProjectionKind::DoubleBrace,
            "abcdefgh",
            "XXXXXXXX".to_string(),
            Vec::new(),
            vec![paired(0..4, 0..4), paired(2..6, 2..6)],
        );
        let error = owned
            .commit(CandidatePlan {
                placement,
                ..plan(
                    ProjectionKind::DoubleBrace,
                    class_declaration(&definition),
                    vec![write(method_body(&method, 0), "second")],
                )
            })
            .expect_err("the slot is taken");
        assert_eq!(
            error,
            Conflict::SameSlotWrite {
                candidate: ProjectionKind::DoubleBrace,
                existing: CommitId(0),
                existing_channel: ProjectionKind::EnumSwitch,
                slot: method_body(&method, 0),
            },
            "the slot claim is reported before the retained diagnostic"
        );
    }

    #[test]
    fn a_refused_candidate_answers_its_revision_before_the_diagnostic_it_kept() {
        let definition = definition("RefusedRevision");
        let mut ledger = ClassModificationPlan::new();
        let first = ledger.bind_text("abcdefgh");
        let rejected = ledger.paired_writer_placement(
            ProjectionKind::MemberFold,
            "abcdefgh",
            "abcdefgX".to_string(),
            Vec::new(),
            Vec::new(),
        );
        assert!(
            matches!(rejected, Placement::Rejected { .. }),
            "the input is not canonical"
        );

        // Re-binding supersedes the revision the refusal was read at, so the ledger reports the
        // stale revision rather than the diagnostic it retained.
        let rebound = ledger.bind_text("abcdefgh");
        let error = ledger
            .commit(CandidatePlan {
                placement: rejected,
                ..plan(
                    ProjectionKind::MemberFold,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect_err("the refusal was read at a superseded revision");
        assert_eq!(
            error,
            Conflict::StaleTextRevision {
                candidate: ProjectionKind::MemberFold,
                expected: rebound,
                actual: first,
            }
        );

        // With no text bound at all, the same precedence holds over an unbound revision.
        let mut unbound = ClassModificationPlan::new();
        let error = unbound
            .commit(CandidatePlan {
                placement: Placement::Rejected {
                    base: TextRevision::for_text(0, ""),
                    conflict: Box::new(Conflict::InvalidByteRange {
                        candidate: ProjectionKind::MemberFold,
                        start: 0,
                        end: 8,
                        text_len: 0,
                    }),
                },
                ..plan(
                    ProjectionKind::MemberFold,
                    class_declaration(&definition),
                    Vec::new(),
                )
            })
            .expect_err("no text is bound");
        assert_eq!(
            error,
            Conflict::TextNotBound {
                candidate: ProjectionKind::MemberFold,
            }
        );
    }

    #[test]
    fn a_writer_reports_its_first_failure_and_publishes_nothing() {
        let definition = definition("Precedence");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("abcdefgh");

        // Overlap outranks both the tampered gap and the origin the composed text cannot hold.
        let error = commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "abcdefgh",
            "XXXXXXXX",
            vec![paired(0..4, 0..4), paired(2..6, 2..6)],
            vec![derived_span(MemberFamilyDerivedKind::OuterSuperCall, 4, 9)],
        )
        .expect_err("the writer's own spans overlap");
        assert_eq!(
            error,
            Conflict::OverlappingTextEdit {
                candidate: ProjectionKind::EnumSwitch,
                first: 0..4,
                second: 2..6,
            }
        );

        // With the spans ordered, the tampered gap outranks the origin that does not fit.
        let error = commit_writer(
            &mut ledger,
            ProjectionKind::DoubleBrace,
            class_declaration(&definition),
            "abcdefgh",
            "abcXffgh",
            vec![paired(3..4, 3..4)],
            vec![derived_span(MemberFamilyDerivedKind::OuterSuperCall, 6, 12)],
        )
        .expect_err("the trailing gap was tampered with");
        assert_eq!(
            error,
            Conflict::NonVerbatimAssemblyGap {
                candidate: ProjectionKind::DoubleBrace,
                gap_old: 4..8,
                gap_new: 4..8,
            }
        );

        // Verbatim gaps and a stated origin leaving the composed text: the origin is refused.
        let error = commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            "abcdefgh",
            "abcXefgh",
            vec![paired(3..4, 3..4)],
            vec![derived_span(MemberFamilyDerivedKind::OuterSuperCall, 6, 12)],
        )
        .expect_err("the placed span runs past the composed text");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::MemberFold,
                start: 6,
                end: 12,
                text_len: 8,
            }
        );

        assert_eq!(ledger.text(), Some("abcdefgh"));
        assert_eq!(ledger.text_revision(), Some(bound));
        assert!(ledger.committed().is_empty());
        assert!(ledger.live_derived().is_empty());
    }

    #[test]
    fn two_successive_writer_transactions_carry_supplementary_utf8_and_relocate_derived_spans() {
        let definition = definition("Supplementary");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("class A {\n    int x = 1;\n}\n");

        // First commit: a comment line with a 4-byte emoji above the field. Both derived spans
        // are stated in the assembled text's own coordinates: the emoji at 17..21 and the field
        // at 29..39.
        let first = commit_writer(
            &mut ledger,
            ProjectionKind::IntegerConstantNames,
            class_declaration(&definition),
            "class A {\n    int x = 1;\n}\n",
            "class A {\n    // 😀 π\n    int x = 1;\n}\n",
            vec![paired(10..10, 10..25)],
            vec![
                derived_span(MemberFamilyDerivedKind::HiddenCaptureWrite, 17, 21),
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 29, 39),
            ],
        )
        .expect("the comment insertion commits");
        let after_first = "class A {\n    // 😀 π\n    int x = 1;\n}\n";
        assert_eq!(first.new_text.as_deref(), Some(after_first));
        assert_eq!(
            first.placed_derived,
            vec![
                derived_span(MemberFamilyDerivedKind::HiddenCaptureWrite, 17, 21),
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 29, 39),
            ]
        );
        assert!(first.relocated_prior_derived.is_empty());
        assert_eq!(
            &after_first[17..21],
            "😀",
            "the placed span lands on the emoji"
        );
        assert_eq!(
            &after_first[29..39],
            "int x = 1;",
            "the placed span lands on the field"
        );

        // Second commit: insert a line carrying the supplementary character 𐐷 before the field.
        // Every derived span of the first commit relocates through the insertion or is reported.
        let second = commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            "class A {\n    // 😀 π\n    int x = 1;\n}\n",
            "class A {\n    // 😀 π\n    int 𐐷 = 5;\n    int x = 1;\n}\n",
            vec![paired(25..25, 25..43)],
            vec![derived_span(
                MemberFamilyDerivedKind::MemberGenericSignature,
                33,
                37,
            )],
        )
        .expect("the supplementary insertion commits");
        let after_second = "class A {\n    // 😀 π\n    int 𐐷 = 5;\n    int x = 1;\n}\n";
        assert_eq!(second.new_text.as_deref(), Some(after_second));

        // The emoji's span sits wholly before the insertion point and stays put; the field's
        // span sits wholly after it and shifts by the insertion's 18 bytes.
        assert_eq!(
            second.relocated_prior_derived,
            vec![
                (
                    CommitId(0),
                    derived_span(MemberFamilyDerivedKind::HiddenCaptureWrite, 17, 21)
                ),
                (
                    CommitId(0),
                    derived_span(MemberFamilyDerivedKind::IntegerConstantName, 47, 57)
                ),
            ]
        );
        assert_eq!(
            second.placed_derived,
            vec![derived_span(
                MemberFamilyDerivedKind::MemberGenericSignature,
                33,
                37
            )]
        );

        // Every surviving derived span slices the exact expected substring out of the final text.
        let final_text = ledger.text().expect("the ledger holds the final text");
        assert_eq!(final_text, after_second);
        for (commit, projection) in ledger.live_derived() {
            let slice = &final_text[projection.start..projection.end];
            match (commit, projection.kind) {
                (CommitId(1), MemberFamilyDerivedKind::MemberGenericSignature) => {
                    assert_eq!(slice, "𐐷")
                }
                (CommitId(0), MemberFamilyDerivedKind::HiddenCaptureWrite) => {
                    assert_eq!(slice, "😀")
                }
                (CommitId(0), MemberFamilyDerivedKind::IntegerConstantName) => {
                    assert_eq!(slice, "int x = 1;")
                }
                other => panic!("unexpected live derived span: {other:?}"),
            }
        }
        assert_eq!(
            ledger
                .committed()
                .iter()
                .map(|receipt| receipt
                    .text_revision_after
                    .map(|revision| revision.generation))
                .collect::<Vec<_>>(),
            vec![Some(1), Some(2)],
            "each text-bearing commit advances the generation once"
        );
    }

    #[test]
    fn a_method_replacement_shifts_its_local_spans_once_and_refuses_one_leaving_them() {
        let definition = definition("Replaced");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("class A {\n    void run() {}\n}\n");
        // A prior commit leaves one span past the method the replacement rewrites.
        commit_writer(
            &mut ledger,
            ProjectionKind::IntegerConstantNames,
            class_declaration(&definition),
            "class A {\n    void run() {}\n}\n",
            "class A {\n    void run() {}\n}\n",
            Vec::new(),
            vec![derived_span(
                MemberFamilyDerivedKind::IntegerConstantName,
                28,
                30,
            )],
        )
        .expect("the seed commits");

        let replacement = "    void run() {\n        int x = 0;\n    }\n";
        let zero = replacement.find('0').expect("the replacement holds a zero");
        let committed = ledger
            .commit(replacement_plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                ledger.text_revision().expect("the ledger holds text"),
                10..28,
                replacement,
                vec![
                    derived_span(
                        MemberFamilyDerivedKind::MemberMethodDeclaration,
                        0,
                        replacement.len(),
                    ),
                    derived_span(MemberFamilyDerivedKind::IntegerConstantName, zero, zero + 1),
                ],
            ))
            .expect("the replacement commits");
        let after = "class A {\n    void run() {\n        int x = 0;\n    }\n}\n";
        assert_eq!(committed.new_text.as_deref(), Some(after));
        assert_eq!(
            committed.placed_derived,
            vec![
                derived_span(
                    MemberFamilyDerivedKind::MemberMethodDeclaration,
                    10,
                    10 + replacement.len(),
                ),
                derived_span(
                    MemberFamilyDerivedKind::IntegerConstantName,
                    10 + zero,
                    11 + zero,
                ),
            ],
            "each local span shifts once, by the replacement's own start"
        );
        assert_eq!(&after[10..10 + replacement.len()], replacement);
        assert_eq!(&after[10 + zero..11 + zero], "0");
        // The seed's span sat wholly past the replaced bytes, so it follows the net growth of the
        // one edit the replacement applied.
        let delta = replacement.len() - 18;
        assert_eq!(
            committed.relocated_prior_derived,
            vec![(
                CommitId(0),
                derived_span(
                    MemberFamilyDerivedKind::IntegerConstantName,
                    28 + delta,
                    30 + delta
                )
            )]
        );
        assert_eq!(&after[28 + delta..30 + delta], "}\n");

        // The placed spans name bytes of the replacement, so one that leaves them is refused even
        // where its shifted bytes would land on boundaries of the unit's closing brace.
        let error = ledger
            .commit(replacement_plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                ledger.text_revision().expect("the ledger holds text"),
                10..10 + replacement.len(),
                replacement,
                vec![derived_span(
                    MemberFamilyDerivedKind::IntegerConstantName,
                    0,
                    replacement.len() + 2,
                )],
            ))
            .expect_err("the span leaves the replacement's own text");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::DoubleBrace,
                start: 0,
                end: replacement.len() + 2,
                text_len: replacement.len(),
            }
        );
        assert_eq!(ledger.text().expect("the ledger holds text"), after);
        assert_eq!(
            ledger.committed().len(),
            2,
            "the refused replacement leaves no receipt"
        );
    }

    /// The nested enum root's transaction in miniature: two method rewrites and the child type
    /// inserted before the closing brace commit as one group. Every range is stated in the bound
    /// text's own bytes — 𐐷 is four of them — and the seed's span sits in the gap the second
    /// rewrite and the insertion leave, so the group has to carry it across its own edits.
    #[test]
    fn a_local_group_rewrites_several_methods_and_inserts_the_child_in_one_transaction() {
        let definition = definition("LocalGroup");
        // `class A{a(){` 0..12, 𐐷 12..16, `}` 16..17, `b(){}` 17..22, `c()` 22..25, `}` 25..26.
        let original = "class A{a(){𐐷}b(){}c()}";
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text(original);
        // The seed's span sits between the second rewrite and the insertion.
        commit_writer(
            &mut ledger,
            ProjectionKind::IntegerConstantNames,
            class_declaration(&definition),
            original,
            original,
            Vec::new(),
            vec![derived_span(
                MemberFamilyDerivedKind::IntegerConstantName,
                22,
                25,
            )],
        )
        .expect("the seed commits");

        // `class A{a(){𐐷𐐷}b(){y();}c()` 0..33, `\nenum E{A,B}\n` 33..46, `}` 46..47.
        let child = "\nenum E{A,B}\n";

        let committed = ledger
            .commit(local_edits_plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                ledger.text_revision().expect("the ledger holds text"),
                vec![
                    local_edit(
                        12..16,
                        "𐐷𐐷",
                        vec![derived_span(
                            MemberFamilyDerivedKind::IntegerConstantName,
                            0,
                            4,
                        )],
                    ),
                    local_edit(
                        17..22,
                        "b(){y();}",
                        vec![derived_span(
                            MemberFamilyDerivedKind::MemberMethodDeclaration,
                            0,
                            9,
                        )],
                    ),
                    local_edit(
                        25..25,
                        child,
                        vec![derived_span(
                            MemberFamilyDerivedKind::NestedEnumDeclaration,
                            0,
                            child.len(),
                        )],
                    ),
                ],
            ))
            .expect("the group commits");

        let after = "class A{a(){𐐷𐐷}b(){y();}c()\nenum E{A,B}\n}";
        assert_eq!(committed.new_text.as_deref(), Some(after));
        assert_eq!(ledger.text(), Some(after));
        assert_eq!(
            committed.placed_derived,
            vec![
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 12, 16),
                derived_span(MemberFamilyDerivedKind::MemberMethodDeclaration, 21, 30),
                derived_span(MemberFamilyDerivedKind::NestedEnumDeclaration, 33, 46),
            ],
            "each fragment's spans land where that fragment landed, in edit order"
        );
        // The seed's span sat in the gap between the second rewrite and the insertion, so it
        // follows both rewrites' growth and nothing else.
        assert_eq!(
            committed.relocated_prior_derived,
            vec![(
                CommitId(0),
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 30, 33)
            )]
        );
        assert_eq!(&after[30..33], "c()");
        assert_eq!(
            committed
                .receipt
                .text_revision_after
                .map(|revision| (revision.generation, revision.byte_len)),
            Some((2, after.len())),
            "the whole text is placed again as one revision"
        );

        // The group is one transaction: stated in the text it would edit, a repeated insertion
        // point and a range that cuts `𐐷` are both refused before the ledger moves.
        let base = ledger.text_revision().expect("the ledger holds text");
        let error = ledger
            .commit(local_edits_plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                base,
                vec![
                    local_edit(46..46, child, Vec::new()),
                    local_edit(46..46, child, Vec::new()),
                ],
            ))
            .expect_err("two insertions at one offset are the overlap they are");
        assert_eq!(
            error,
            Conflict::OverlappingTextEdit {
                candidate: ProjectionKind::NestedEnum,
                first: 46..46,
                second: 46..46,
            }
        );
        let error = ledger
            .commit(local_edits_plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                base,
                vec![local_edit(13..15, "x", Vec::new())],
            ))
            .expect_err("a range that cuts a character is no byte range of the bound text");
        assert_eq!(
            error,
            Conflict::InvalidByteRange {
                candidate: ProjectionKind::NestedEnum,
                start: 13,
                end: 15,
                text_len: after.len(),
            }
        );
        assert_eq!(
            ledger.text(),
            Some(after),
            "a refusal leaves the text as it was"
        );
        assert_eq!(
            ledger.committed().len(),
            2,
            "a refused group leaves no receipt"
        );

        // An empty group replaces nothing: the bound text comes back as it was and adds no span.
        let mut empty = ClassModificationPlan::new();
        let empty_bound = empty.bind_text(original);
        let validated = empty
            .validate(&local_edits_plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                empty_bound,
                Vec::new(),
            ))
            .expect("an empty group places the text it was bound to");
        assert_eq!(validated.new_text.as_deref(), Some(original));
        assert!(validated.placed_derived.is_empty());
    }

    /// The bridge shape in miniature: the class declaration of the bound text is carried while
    /// the group rewrites a method and inserts a comment above the declaration. The carried range
    /// opens on the insertion's own offset and covers the four bytes of 😀, so it shifts whole;
    /// the prior origin it overlaps keeps relocating as any other live span does.
    #[test]
    fn carried_spans_shift_through_the_group_and_precede_its_own_spans() {
        let definition = definition("CarriedGroup");
        let span = |kind: MemberFamilyDerivedKind, start: usize, end: usize| {
            MemberFamilyDerivedProjection {
                kind,
                start,
                end,
                anchors: vec![anchor_of(&definition)],
            }
        };
        // 😀 0..4, `class A{` 4..12, `x()` 12..15, `}` 15..16.
        let original = "😀class A{x()}";
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text(original);
        commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            original,
            original,
            Vec::new(),
            vec![span(MemberFamilyDerivedKind::MemberClassDeclaration, 4, 12)],
        )
        .expect("the seed commits");

        // `/*😀*/` 0..8, 😀 8..12, `class A{` 12..20, `y(){}` 20..25, `}` 25..26.
        let committed = ledger
            .commit(carried_edits_plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                ledger.text_revision().expect("the ledger holds text"),
                vec![
                    local_edit(0..0, "/*😀*/", Vec::new()),
                    local_edit(
                        12..15,
                        "y(){}",
                        vec![derived_span(
                            MemberFamilyDerivedKind::MemberMethodDeclaration,
                            0,
                            5,
                        )],
                    ),
                ],
                vec![span(MemberFamilyDerivedKind::MemberClassDeclaration, 0, 12)],
            ))
            .expect("the carried declaration survives both edits");

        let after = "/*😀*/😀class A{y(){}}";
        assert_eq!(committed.new_text.as_deref(), Some(after));
        assert_eq!(
            committed.placed_derived,
            vec![
                span(MemberFamilyDerivedKind::MemberClassDeclaration, 8, 20),
                derived_span(MemberFamilyDerivedKind::MemberMethodDeclaration, 20, 25),
            ],
            "the carried span is emitted first, in the coordinates it shifted into"
        );
        assert_eq!(&after[8..20], "😀class A{");
        assert_eq!(&after[20..25], "y(){}");
        assert_eq!(
            committed.relocated_prior_derived,
            vec![(
                CommitId(0),
                span(MemberFamilyDerivedKind::MemberClassDeclaration, 12, 20)
            )],
            "a carried group relocates the prior origins exactly as any other group does"
        );
        assert_eq!(&after[12..20], "class A{");
    }

    /// A carried span is only as good as the bytes it was proven against: the group refuses the
    /// whole candidate, before it publishes text, when an edit takes any of them.
    #[test]
    fn a_carried_span_the_group_does_not_keep_whole_is_refused_before_the_ledger_moves() {
        let definition = definition("CarriedRefused");
        let original = "😀class A{x()}";
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text(original);
        let base = ledger.text_revision().expect("the ledger holds text");
        let rewrite = || vec![local_edit(12..15, "y(){}", Vec::new())];

        let refused = |plan: &mut ClassModificationPlan,
                       carried: Vec<MemberFamilyDerivedProjection>,
                       edits: Vec<LocalSourceEdit>| {
            let stated = carried[0].start..carried[0].end;
            assert_eq!(
                plan.commit(carried_edits_plan(
                    ProjectionKind::NestedEnum,
                    class_declaration(&definition),
                    base,
                    edits,
                    carried,
                ))
                .expect_err("the carried span no longer names its own bytes"),
                Conflict::InvalidDerivedRange {
                    candidate: ProjectionKind::NestedEnum,
                    start: stated.start,
                    end: stated.end,
                    text_len: original.len(),
                }
            );
        };

        // An empty carried range states no span to carry.
        refused(
            &mut ledger,
            vec![derived_span(
                MemberFamilyDerivedKind::MemberClassDeclaration,
                6,
                6,
            )],
            rewrite(),
        );
        // A range that cuts 😀 is no range of the bound text: 2..7 starts inside its four bytes.
        refused(
            &mut ledger,
            vec![derived_span(
                MemberFamilyDerivedKind::MemberClassDeclaration,
                2,
                7,
            )],
            rewrite(),
        );
        // The rewrite replaces `x()`, which this span was proven across.
        refused(
            &mut ledger,
            vec![derived_span(
                MemberFamilyDerivedKind::MemberClassDeclaration,
                12,
                16,
            )],
            rewrite(),
        );
        // An insertion strictly inside the carried range grows it past the width it was proven at.
        refused(
            &mut ledger,
            vec![derived_span(
                MemberFamilyDerivedKind::MemberClassDeclaration,
                4,
                12,
            )],
            vec![local_edit(8..8, "//", Vec::new())],
        );

        assert_eq!(ledger.text(), Some(original), "no refusal places text");
        assert_eq!(
            ledger.text_revision(),
            Some(base),
            "no refusal advances the revision"
        );
        assert!(
            ledger.live_derived().is_empty(),
            "no refusal adds a live span"
        );
        assert!(ledger.committed().is_empty(), "no refusal leaves a receipt");
    }

    /// The writer shape: one origin vector recorded in the text the candidate's own edits produce
    /// — `//` inserted at the head, `x()` rewritten as `y(){𐐷}` — so one origin crosses the
    /// inserted bytes and the preserved class header, and none of them is stated in the bound
    /// text. The vector arrives out of order and is placed as it was stated.
    #[test]
    fn writer_replacements_place_one_ordered_vector_in_the_post_edit_text() {
        let definition = definition("WriterGroup");
        let span = |kind: MemberFamilyDerivedKind, start: usize, end: usize| {
            MemberFamilyDerivedProjection {
                kind,
                start,
                end,
                anchors: vec![anchor_of(&definition)],
            }
        };
        // 😀 0..4, `class A{` 4..12, `x()` 12..15, `}` 15..16.
        let original = "😀class A{x()}";
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text(original);
        commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            original,
            original,
            Vec::new(),
            vec![
                span(MemberFamilyDerivedKind::MemberClassDeclaration, 4, 12),
                span(MemberFamilyDerivedKind::MemberMethodDeclaration, 12, 15),
            ],
        )
        .expect("the seed commits");

        // `//` 0..2, 😀 2..6, `class A{` 6..14, `y(){` 14..18, 𐐷 18..22, `}` 22..23, `}` 23..24.
        let committed = ledger
            .commit(writer_replacements_plan(
                ProjectionKind::NestedEnum,
                class_declaration(&definition),
                ledger.text_revision().expect("the ledger holds text"),
                vec![(0..0, "//".to_string()), (12..15, "y(){𐐷}".to_string())],
                vec![
                    span(MemberFamilyDerivedKind::MemberMethodDeclaration, 14, 22),
                    span(MemberFamilyDerivedKind::MemberClassDeclaration, 0, 14),
                    span(MemberFamilyDerivedKind::OuterSuperCall, 24, 24),
                ],
            ))
            .expect("the writer's one vector commits");

        let after = "//😀class A{y(){𐐷}}";
        assert_eq!(committed.new_text.as_deref(), Some(after));
        assert_eq!(ledger.text(), Some(after));
        assert_eq!(&after[0..14], "//😀class A{");
        assert_eq!(&after[14..22], "y(){𐐷");
        assert_eq!(
            committed.placed_derived,
            vec![
                span(MemberFamilyDerivedKind::MemberMethodDeclaration, 14, 22),
                span(MemberFamilyDerivedKind::MemberClassDeclaration, 0, 14),
                span(MemberFamilyDerivedKind::OuterSuperCall, 24, 24),
            ],
            "the vector is placed whole and in the order the writer stated it, zero-width included"
        );
        assert_eq!(
            committed.relocated_prior_derived,
            vec![(
                CommitId(0),
                span(MemberFamilyDerivedKind::MemberClassDeclaration, 6, 14)
            )],
            "the kept header shifts by the insertion; the rewritten method's origin drops"
        );
        assert_eq!(&after[6..14], "class A{");
        assert_eq!(
            committed
                .receipt
                .text_revision_after
                .map(|revision| (revision.generation, revision.byte_len)),
            Some((2, after.len())),
            "the composed text is placed as one revision"
        );
    }

    /// The writer's vector is checked against the text its edits compose, not the bound text: a
    /// range past its end, or one cutting the character the edits kept, is refused there — and the
    /// slot the same candidate writes never transfers.
    #[test]
    fn writer_replacements_refuse_ranges_the_composed_text_does_not_hold() {
        let definition = definition("WriterRefusal");
        let method = method_id(&definition, b"run");
        let mut ledger = ClassModificationPlan::new();
        let original = "😀class A{x()}";
        let base = ledger.bind_text(original);
        // `//😀class A{x()}`: `//` 0..2, 😀 2..6, `class A{` 6..14, `x()` 14..17, `}` 17..18.
        let insertion = || vec![(0..0, "//".to_string())];
        let candidate = |channel: ProjectionKind, derived| CandidatePlan {
            edits: vec![write(method_body(&method, 0), "body")],
            placement: Placement::WriterReplacements {
                base,
                edits: insertion(),
                derived,
            },
            ..plan(
                channel,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                Vec::new(),
            )
        };

        let error = ledger
            .commit(candidate(
                ProjectionKind::MemberFold,
                vec![derived_span(
                    MemberFamilyDerivedKind::OuterSuperCall,
                    17,
                    25,
                )],
            ))
            .expect_err("the stated range runs past the text the edits compose");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::MemberFold,
                start: 17,
                end: 25,
                text_len: 18,
            }
        );

        // 3..4 starts and ends inside the four bytes 😀 sits at in the composed text, so it is no
        // range of the text the writer recorded, even though `3..4` never appears in the base.
        let error = ledger
            .commit(candidate(
                ProjectionKind::MemberFold,
                vec![derived_span(MemberFamilyDerivedKind::OuterSuperCall, 3, 4)],
            ))
            .expect_err("the stated range cuts a supplementary character in the composed text");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::MemberFold,
                start: 3,
                end: 4,
                text_len: 18,
            }
        );

        assert_eq!(ledger.text(), Some(original), "no refusal places text");
        assert_eq!(
            ledger.text_revision(),
            Some(base),
            "no refusal advances the revision"
        );
        assert!(
            ledger.live_derived().is_empty(),
            "no refusal adds a live origin"
        );
        assert!(ledger.committed().is_empty(), "no refusal leaves a receipt");

        // Both refused candidates wrote a slot nobody owns: had that claim stuck, this candidate
        // would be refused. It commits, and takes the id the refusals never spent.
        let committed = ledger
            .commit(candidate(
                ProjectionKind::Bridge,
                vec![derived_span(
                    MemberFamilyDerivedKind::OuterSuperCall,
                    18,
                    18,
                )],
            ))
            .expect("the retry commits");
        assert_eq!(committed.receipt.id, CommitId(0));
        assert_eq!(
            committed.receipt.written_slots,
            vec![method_body(&method, 0)]
        );
        assert_eq!(ledger.text(), Some("//😀class A{x()}"));
        assert_eq!(
            committed
                .receipt
                .text_revision_after
                .map(|revision| (revision.generation, revision.byte_len)),
            Some((1, 18))
        );
    }

    /// Seeds `abcd𐐷efgh` with derived spans over 𐐷 (`4..8`), `ef` (`8..10`) and `gh`
    /// (`10..12`), then commits one candidate whose writer inserts `😀😀` at `0..0` and
    /// replaces `8..10` with `Q`. Both paired spans are stated in the seed's coordinates.
    fn carried_through_two_edits() -> (ClassModificationPlan, CommittedCandidate<String>) {
        let definition = definition("Carried");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("abcd𐐷efgh");
        commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "abcd𐐷efgh",
            "abcd𐐷efgh",
            Vec::new(),
            vec![
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 4, 8),
                derived_span(MemberFamilyDerivedKind::HiddenCaptureWrite, 8, 10),
                derived_span(MemberFamilyDerivedKind::MemberGenericSignature, 10, 12),
            ],
        )
        .expect("the seed commit carries text");
        let committed = commit_writer(
            &mut ledger,
            ProjectionKind::MemberFold,
            class_declaration(&definition),
            "abcd𐐷efgh",
            "😀😀abcd𐐷Qgh",
            vec![paired(0..0, 0..8), paired(8..10, 16..17)],
            Vec::new(),
        )
        .expect("the candidate commits");
        (ledger, committed)
    }

    #[test]
    fn carried_spans_relate_to_their_original_range_across_one_candidates_edits() {
        let (ledger, committed) = carried_through_two_edits();
        let text = "😀😀abcd𐐷Qgh";
        assert_eq!(committed.new_text.as_deref(), Some(text));
        assert_eq!(ledger.text(), Some(text));
        // The insertion shifts 𐐷 and gh by 8; the replacement after 𐐷 leaves it, drops
        // ef and shrinks gh's start by one. None of it shifts 𐐷 a second time.
        let carried = vec![
            (
                CommitId(0),
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 12, 16),
            ),
            (
                CommitId(0),
                derived_span(MemberFamilyDerivedKind::MemberGenericSignature, 17, 19),
            ),
        ];
        assert_eq!(committed.relocated_prior_derived, carried);
        assert_eq!(ledger.live_derived(), carried.as_slice());
        assert_eq!(&text[12..16], "𐐷");
        assert_eq!(&text[17..19], "gh");
    }

    #[test]
    fn derived_spans_must_land_on_the_final_text() {
        let definition = definition("DerivedRange");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("abc");

        let error = commit_writer(
            &mut ledger,
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            "abc",
            "abc",
            Vec::new(),
            vec![derived_span(MemberFamilyDerivedKind::OuterSuperCall, 1, 9)],
        )
        .expect_err("the placed span runs past the composed text");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::EnumSwitch,
                start: 1,
                end: 9,
                text_len: 3,
            }
        );

        // A placed span that cuts a supplementary character of the composed text lands off a
        // character boundary.
        let error = commit_writer(
            &mut ledger,
            ProjectionKind::DoubleBrace,
            class_declaration(&definition),
            "abc",
            "aa😀bbc",
            vec![paired(1..1, 1..7)],
            vec![derived_span(
                MemberFamilyDerivedKind::HiddenOuterSuperBridge,
                3,
                4,
            )],
        )
        .expect_err("the span 3..4 cuts the emoji in two");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::DoubleBrace,
                start: 3,
                end: 4,
                text_len: 9,
            }
        );
    }

    #[test]
    fn a_failed_commit_leaves_every_ledger_field_untouched() {
        let definition = definition("Atomic");
        let method = method_id(&definition, b"run");
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text("0123456789");

        ledger
            .commit(closed_generic_plan(
                ProjectionKind::DeclaredGenericTypes,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write(method_body(&method, 0), "body")],
            ))
            .expect("the member-slot commit populates the claim tables");
        commit_writer(
            &mut ledger,
            ProjectionKind::IntegerConstantNames,
            class_declaration(&definition),
            "0123456789",
            "01XY23456789",
            vec![paired(2..2, 2..4)],
            vec![
                derived_span(MemberFamilyDerivedKind::IntegerConstantName, 2, 3),
                derived_span(MemberFamilyDerivedKind::MemberClassDeclaration, 5, 7),
            ],
        )
        .expect("the text commit populates text and derived spans");

        let committed = ledger.committed().to_vec();
        let live = ledger.live_derived().to_vec();
        let text = ledger.text().unwrap().to_string();

        // The candidate passes every ownership check — its compose would transfer the slot —
        // and only fails deep inside text validation. Atomicity means none of that sticks.
        let placement = ledger.paired_writer_placement(
            ProjectionKind::MemberFold,
            "0123456789",
            "01XY23456789".to_string(),
            Vec::new(),
            vec![paired(0..4, 0..4), paired(2..6, 2..6)],
        );
        let failing = CandidatePlan {
            edits: vec![write_composed(
                method_body(&method, 0),
                "composed body",
                CompositionContract::DeclaredBodyOverDeclaration,
            )],
            placement,
            ..plan(
                ProjectionKind::MemberFold,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                Vec::new(),
            )
        };
        let error = ledger
            .commit(failing)
            .expect_err("the candidate's own spans overlap");
        assert!(matches!(error, Conflict::OverlappingTextEdit { .. }));
        assert_eq!(ledger.committed(), committed.as_slice());
        assert_eq!(ledger.live_derived(), live.as_slice());
        assert_eq!(ledger.text(), Some(text.as_str()));

        // The compose never transferred: a plain write still reports the original owner.
        let error = ledger
            .commit(plan(
                ProjectionKind::DoubleBrace,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write(method_body(&method, 0), "plain body")],
            ))
            .expect_err("the slot is still owned by the first commit");
        assert_eq!(
            error,
            Conflict::SameSlotWrite {
                candidate: ProjectionKind::DoubleBrace,
                existing: CommitId(0),
                existing_channel: ProjectionKind::DeclaredGenericTypes,
                slot: method_body(&method, 0),
            }
        );

        // And the commit id never skipped a beat.
        let next = ledger
            .commit(plan(
                ProjectionKind::Bridge,
                class_declaration(&definition),
                Vec::new(),
            ))
            .expect("the retry commits");
        assert_eq!(next.receipt.id, CommitId(2));
    }

    #[test]
    fn one_candidate_may_not_claim_the_same_thing_twice_or_against_itself() {
        let definition = definition("Duplicates");
        let method = method_id(&definition, b"run");
        let method_target = Declaration::Method {
            id: method.clone(),
            index: 0,
        };
        let mut ledger = ClassModificationPlan::new();

        let error = ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                method_target.clone(),
                vec![
                    write(method_body(&method, 0), "first"),
                    write(method_body(&method, 0), "second"),
                ],
            ))
            .expect_err("one slot claimed twice by one candidate");
        assert_eq!(
            error,
            Conflict::DuplicateCandidateEdit {
                candidate: ProjectionKind::EnumSwitch,
                slot: method_body(&method, 0),
            }
        );

        let error = ledger
            .commit(plan(
                ProjectionKind::DoubleBrace,
                method_target.clone(),
                vec![hide(method_target.clone()), hide(method_target.clone())],
            ))
            .expect_err("one target hidden twice by one candidate");
        assert_eq!(
            error,
            Conflict::DuplicateCandidateHide {
                candidate: ProjectionKind::DoubleBrace,
                target: method_target.clone(),
            }
        );

        let error = ledger
            .commit(plan(
                ProjectionKind::MemberFold,
                method_target.clone(),
                vec![
                    write(method_body(&method, 0), "body"),
                    hide(method_target.clone()),
                ],
            ))
            .expect_err("the candidate hides what it itself writes");
        assert_eq!(
            error,
            Conflict::CandidateSelfConflict {
                candidate: ProjectionKind::MemberFold,
                target: method_target,
            }
        );
        assert!(ledger.committed().is_empty());
    }

    #[test]
    fn ensure_text_bound_hashes_once_and_then_answers_the_cached_revision() {
        let mut ledger = ClassModificationPlan::new();
        let first = ledger.ensure_text_bound("class T {}");
        assert_eq!(first.generation, 0);
        let again = ledger.ensure_text_bound("another text entirely");
        assert_eq!(first, again, "ensure never re-binds");
        assert_eq!(ledger.text(), Some("class T {}"));
        assert_eq!(ledger.text_revision(), Some(first));
    }

    #[test]
    fn relocation_follows_the_consensus_offset_rules() {
        let at = |start: usize, end: usize, replacement: &str| AppliedEdit {
            old: start..end,
            new_len: replacement.len(),
        };

        // An insertion right before the method declaration at 10..20 shifts the whole range.
        assert_eq!(
            relocate(&(10..20), &[at(10, 10, "@Override\n")]),
            Some(20..30)
        );
        // An insertion right after the range leaves it alone.
        assert_eq!(relocate(&(10..20), &[at(20, 20, "}")]), Some(10..20));
        // An insertion strictly inside the range grows its end.
        assert_eq!(relocate(&(10..20), &[at(15, 15, "xx")]), Some(10..22));
        // A replacement wholly before shifts both edges by its delta.
        assert_eq!(relocate(&(10..20), &[at(0, 4, "longer!")]), Some(13..23));
        // A replacement wholly after leaves the range alone.
        assert_eq!(relocate(&(10..20), &[at(20, 24, "x")]), Some(10..20));
        // A replacement overlapping the range invalidates it: those bytes need a new origin.
        assert_eq!(relocate(&(10..20), &[at(8, 12, "zz")]), None);
        // An empty carried range at the insertion point shifts with the insertion.
        assert_eq!(relocate(&(10..10), &[at(10, 10, "ab")]), Some(12..12));
        // Byte offsets are UTF-8 bytes: a 4-byte character before the range shifts it by 4.
        assert_eq!(relocate(&(5..9), &[at(0, 0, "𐐷")]), Some(9..13));
    }

    /// A recovered method body is one slice. An insertion inside that slice is not part of the
    /// body, so the origin is dropped instead of grown. The same insertion still grows another
    /// derived kind, which is what shows `relocate` itself was left alone.
    #[test]
    fn method_body_origin_drops_when_a_zero_width_insertion_lands_inside() {
        let definition = definition("BodyOriginInside");
        let text = "0123456789abcdefghij";
        assert!(text.len() >= 20 && text.is_char_boundary(10) && text.is_char_boundary(20));
        assert!(text[10..20].is_ascii());

        let mut body = ClassModificationPlan::new();
        let bound = body.bind_text(text);
        body.append_bound_derived([derived_span(
            MemberFamilyDerivedKind::MethodBodyOrigin,
            10,
            20,
        )]);
        let committed = body
            .commit(replacement_plan(
                ProjectionKind::NestedAnnotation,
                class_declaration(&definition),
                bound,
                15..15,
                "xyz",
                Vec::new(),
            ))
            .expect("the interior insertion commits");
        assert_eq!(
            committed.new_text.as_deref(),
            Some("0123456789abcdexyzfghij")
        );
        assert!(
            body.live_derived().iter().all(|(_, projection)| {
                projection.kind != MemberFamilyDerivedKind::MethodBodyOrigin
            }),
            "an interior insertion must not keep a stretched method-body origin"
        );

        let mut declaration = ClassModificationPlan::new();
        let bound = declaration.bind_text(text);
        declaration.append_bound_derived([derived_span(
            MemberFamilyDerivedKind::MemberMethodDeclaration,
            10,
            20,
        )]);
        declaration
            .commit(replacement_plan(
                ProjectionKind::NestedAnnotation,
                class_declaration(&definition),
                bound,
                15..15,
                "xyz",
                Vec::new(),
            ))
            .expect("the same insertion commits for another kind");
        assert_eq!(
            declaration.live_derived(),
            &[(
                CommitId(0),
                derived_span(MemberFamilyDerivedKind::MemberMethodDeclaration, 10, 23),
            )]
        );
    }

    #[test]
    fn receipts_record_ids_channels_and_origins_in_commit_order() {
        let definition = definition("Receipts");
        let method = method_id(&definition, b"run");
        let mut ledger = ClassModificationPlan::new();

        let committed = ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                vec![
                    Edit::Marker {
                        line: "// jarde: not recovered".to_string(),
                        origins: vec![OriginSeed::Metadata(anchor_of(&definition))],
                    },
                    Edit::Write {
                        slot: method_body(&method, 0),
                        payload: "body".to_string(),
                        compose: None,
                        origins: vec![
                            OriginSeed::MethodBci {
                                method: method.clone(),
                                bci: 7,
                            },
                            OriginSeed::MethodOriginSet(OriginSet::new(Origin::direct(3))),
                            OriginSeed::Derived {
                                kind: MemberFamilyDerivedKind::MemberConstruction,
                                anchors: vec![anchor_of(&definition)],
                            },
                        ],
                    },
                ],
            ))
            .expect("the candidate commits");
        assert_eq!(committed.receipt.id, CommitId(0));
        assert_eq!(committed.receipt.channel, ProjectionKind::EnumSwitch);
        assert_eq!(committed.receipt.markers, vec!["// jarde: not recovered"]);
        assert_eq!(
            committed.receipt.origins,
            vec![
                OriginSeed::Metadata(anchor_of(&definition)),
                OriginSeed::MethodBci {
                    method: method.clone(),
                    bci: 7,
                },
                OriginSeed::MethodOriginSet(OriginSet::new(Origin::direct(3))),
                OriginSeed::Derived {
                    kind: MemberFamilyDerivedKind::MemberConstruction,
                    anchors: vec![anchor_of(&definition)],
                },
            ]
        );

        let second = ledger
            .commit(plan(
                ProjectionKind::Bridge,
                class_declaration(&definition),
                Vec::new(),
            ))
            .expect("the second candidate commits");
        assert_eq!(second.receipt.id, CommitId(1), "ids increase monotonically");
        assert_eq!(ledger.committed().len(), 2);
    }

    #[test]
    fn validate_matches_commit_and_the_ledger_stays_put_between_them() {
        let definition = definition("DryRun");
        let method = method_id(&definition, b"run");
        let mut ledger = ClassModificationPlan::new();

        let candidate = plan(
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            vec![write(method_body(&method, 0), "body")],
        );
        let validated = ledger.validate(&candidate).expect("the dry run passes");
        assert_eq!(validated.receipt.id, CommitId(0));
        assert_eq!(validated.slot_claims.len(), 1);
        assert!(validated.hide_claims.is_empty());
        assert_eq!(ledger.committed().len(), 0, "a dry run commits nothing");

        let committed = ledger
            .commit(candidate)
            .expect("the same candidate commits");
        assert_eq!(committed.receipt, validated.receipt);
        assert_eq!(ledger.committed().len(), 1);

        // The same candidate is now a duplicate owner, seen by the dry run too.
        let replay = plan(
            ProjectionKind::EnumSwitch,
            class_declaration(&definition),
            vec![write(method_body(&method, 0), "body")],
        );
        let error = ledger
            .validate(&replay)
            .expect_err("the dry run sees the committed owner");
        assert!(matches!(error, Conflict::SameSlotWrite { .. }));
    }

    #[test]
    fn override_prepend_composes_over_a_declaration_and_not_around_a_hide() {
        let definition = definition("Override");
        let method = method_id(&definition, b"run");
        let slot = method_declaration(&method, 0);
        let target = Declaration::Method {
            id: method.clone(),
            index: 0,
        };

        let mut declarations = ClassModificationPlan::new();
        declarations
            .commit(closed_generic_plan(
                ProjectionKind::DeclaredGenericTypes,
                target.clone(),
                vec![write(slot.clone(), "void run()")],
            ))
            .expect("the generic declaration commits");
        declarations
            .commit(plan(
                ProjectionKind::DirectOverride,
                target.clone(),
                vec![write_composed(
                    slot.clone(),
                    "    @Override\n    void run()",
                    CompositionContract::OverrideAnnotationPrepend,
                )],
            ))
            .expect("the annotation prepends over the accepted declaration");

        let mut hidden = ClassModificationPlan::new();
        hidden
            .commit(plan(
                ProjectionKind::Bridge,
                target.clone(),
                vec![hide(target.clone())],
            ))
            .expect("the method is hidden");
        let error = hidden
            .commit(plan(
                ProjectionKind::DirectOverride,
                target.clone(),
                vec![write_composed(
                    slot,
                    "    @Override\n",
                    CompositionContract::OverrideAnnotationPrepend,
                )],
            ))
            .expect_err("a prepend is not a pass around a hide");
        assert!(matches!(error, Conflict::WriteHiddenTarget { .. }));

        let mut bodies = ClassModificationPlan::new();
        bodies
            .commit(plan(
                ProjectionKind::AssertStatement,
                target.clone(),
                vec![write(method_body(&method, 0), "assert ok;")],
            ))
            .expect("the body commits");
        bodies
            .commit(plan(
                ProjectionKind::MemberFold,
                target.clone(),
                vec![write_composed(
                    method_body(&method, 0),
                    "assert ok;",
                    CompositionContract::FoldRespellEmission,
                )],
            ))
            .expect("a fold re-spells an accepted body");
        bodies
            .commit(plan(
                ProjectionKind::PoolSpelledFallback,
                target,
                vec![write_composed(
                    method_body(&method, 0),
                    "pool spelled",
                    CompositionContract::BaselineFallbackSelection,
                )],
            ))
            .expect("a pool-spelled fallback replaces an accepted body");
    }

    #[test]
    fn override_annotation_insertions_place_every_offset_and_relocate_prior_spans() {
        let definition = definition("InsertedAnnotations");
        let method = method_id(&definition, b"run");
        let target = Declaration::Method {
            id: method.clone(),
            index: 0,
        };
        let text = "class T {\nvoid run() {}\n}\n";

        // One commit writes the text unchanged and leaves a derived span over the declaration at
        // 10..23, so the group's relocation is the same ledger fact every other text placement
        // keeps.
        let mut ledger = ClassModificationPlan::new();
        ledger.bind_text(text);
        commit_writer(
            &mut ledger,
            ProjectionKind::MemberFamily,
            class_declaration(&definition),
            text,
            text,
            Vec::new(),
            vec![derived_span(
                MemberFamilyDerivedKind::MemberConstruction,
                10,
                23,
            )],
        )
        .expect("the identical text commits and places its span");

        // Two insertion points, in the order the caller read them off the base text.
        let revision = ledger.text_revision().expect("the ledger holds text");
        let inserted = ledger
            .commit(insertion_plan(
                ProjectionKind::DirectOverride,
                target.clone(),
                revision,
                vec![10, 14],
            ))
            .expect("both offsets are in bounds, on boundaries, and ascending");
        let after = "class T {\n    @Override\nvoid    @Override\n run() {}\n}\n";
        assert_eq!(inserted.new_text.as_deref(), Some(after));
        assert!(
            inserted.placed_derived.is_empty(),
            "the group places no derived span of its own"
        );
        // The carried span covers the declaration plus the insertion it now contains: the gap
        // shifted by the first insertion, its end grown by the second.
        assert_eq!(
            inserted.relocated_prior_derived,
            vec![(
                CommitId(0),
                derived_span(MemberFamilyDerivedKind::MemberConstruction, 24, 51),
            )]
        );
        assert_eq!(
            &after[24..51],
            "void    @Override\n run() {}",
            "the relocated span still covers the declaration it names"
        );

        // Every offset is checked before the group places a byte. "a😀b": 'a' at 0, the 4-byte
        // emoji at 1..5, 'b' at 5. The first group inserts at 0 — the first offset, 0 included, is
        // not a repeat — and then fails on byte 3, which cuts the emoji; the second reads a legal
        // 5 and then names 1, behind its own cursor; the third names 5 twice, one place for two
        // insertions. Every refusal leaves the text, its revision, and every claim untouched.
        let mut refusals = ClassModificationPlan::new();
        let bound = refusals.bind_text("a😀b");
        let cases = [
            (
                vec![0, 3],
                Conflict::InvalidByteRange {
                    candidate: ProjectionKind::DirectOverride,
                    start: 0,
                    end: 3,
                    text_len: 6,
                },
            ),
            // An offset behind the cursor names no gap at all.
            (
                vec![5, 1],
                Conflict::InvalidByteRange {
                    candidate: ProjectionKind::DirectOverride,
                    start: 5,
                    end: 1,
                    text_len: 6,
                },
            ),
            // A repeated offset is the overlap two zero-width paired spans are refused for.
            (
                vec![5, 5],
                Conflict::OverlappingTextEdit {
                    candidate: ProjectionKind::DirectOverride,
                    first: 5..5,
                    second: 5..5,
                },
            ),
        ];
        for (offsets, expected) in cases {
            let error = refusals
                .commit(insertion_plan(
                    ProjectionKind::DirectOverride,
                    target.clone(),
                    bound,
                    offsets,
                ))
                .expect_err("the offset group is refused");
            assert_eq!(error, expected);
            assert!(refusals.committed().is_empty());
            assert!(refusals.live_derived().is_empty());
            assert_eq!(refusals.text(), Some("a😀b"));
            assert_eq!(refusals.text_revision(), Some(bound));
        }
    }

    #[test]
    fn commit_with_budget_rolls_back_atomically_on_output_cancel_and_elapsed_and_preserves_prefix()
    {
        use jarde_reader::budget::{BudgetDimension, CancellationToken, Limits};

        let def = definition("p/Atomic");
        let first_method = method_id(&def, b"first");
        let second_method = method_id(&def, b"second");
        let hidden_helper = method_id(&def, b"lambda$0");

        let mut ledger = ClassModificationPlan::new();
        let initial_text =
            "class Atomic {\n    int first() { return 1; }\n    int second() { return 2; }\n}\n";
        let base = ledger.bind_text(initial_text);

        // Commit an independent first candidate cleanly.
        let first_candidate = CandidatePlan {
            channel: ProjectionKind::EnumSwitch,
            primary: Declaration::Method {
                id: first_method.clone(),
                index: 0,
            },
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits: vec![write(method_body(&first_method, 0), "first-body")],
            placement: Placement::LocalReplacement {
                base,
                old: 19..44,
                text: "int first() { return 10; }".to_owned(),
                derived: vec![derived_span(
                    MemberFamilyDerivedKind::MethodBodyOrigin,
                    14,
                    24,
                )],
            },
            require_closed_uses: false,
        };
        let generous = |output_bytes: u64| Limits {
            output_bytes,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        };
        let mut full_budget = Budget::new(generous(1 << 16));
        let first_committed = ledger
            .commit_with_budget(first_candidate, &mut full_budget, |validated| {
                validated
                    .new_text
                    .as_ref()
                    .map_or(0, |text| text.len() as u64)
            })
            .expect("independent first candidate commits");
        let rev_after_first = ledger.text_revision().expect("revision after first commit");
        let text_after_first = ledger.text().expect("text after first commit").to_owned();
        let derived_after_first = ledger.live_derived().to_vec();
        let committed_after_first = ledger.committed().to_vec();

        let make_second = |rev: TextRevision| CandidatePlan {
            channel: ProjectionKind::LambdaCompanion,
            primary: Declaration::Method {
                id: second_method.clone(),
                index: 1,
            },
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits: vec![
                write(method_body(&second_method, 1), "second-body"),
                hide(Declaration::Method {
                    id: hidden_helper.clone(),
                    index: 2,
                }),
            ],
            placement: Placement::LocalReplacement {
                base: rev,
                old: 50..76,
                text: "int second() { return 20; }".to_owned(),
                derived: vec![derived_span(
                    MemberFamilyDerivedKind::MethodBodyOrigin,
                    15,
                    25,
                )],
            },
            require_closed_uses: false,
        };

        // 1. OutputBytes one byte short: rolls back second candidate completely, preserves first.
        let mut tight = Budget::new(generous(26));
        let err = ledger
            .commit_with_budget(make_second(rev_after_first), &mut tight, |_| 27)
            .expect_err("tight OutputBytes must stop");
        assert!(matches!(
            err,
            CommitFailure::Stopped(ReaderError::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes,
                ..
            })
        ));
        assert_eq!(ledger.committed(), committed_after_first.as_slice());
        assert_eq!(ledger.text(), Some(text_after_first.as_str()));
        assert_eq!(ledger.text_revision(), Some(rev_after_first));
        assert_eq!(ledger.live_derived(), derived_after_first.as_slice());
        assert_eq!(tight.usage().output_bytes, 0);

        // 2. Cancelled token: stops before apply and charges zero OutputBytes.
        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(generous(1 << 16), token);
        let err = ledger
            .commit_with_budget(make_second(rev_after_first), &mut cancelled, |_| 27)
            .expect_err("cancelled token must stop");
        assert!(matches!(
            err,
            CommitFailure::Stopped(ReaderError::Cancelled { .. })
        ));
        assert_eq!(ledger.committed(), committed_after_first.as_slice());
        assert_eq!(ledger.text(), Some(text_after_first.as_str()));
        assert_eq!(ledger.live_derived(), derived_after_first.as_slice());
        assert_eq!(cancelled.usage().output_bytes, 0);

        // 3. ElapsedMillis = 0: stops before apply and charges zero OutputBytes.
        let mut elapsed = Budget::new(Limits {
            output_bytes: 1 << 16,
            elapsed_millis: 0,
            ..Limits::default()
        });
        let err = ledger
            .commit_with_budget(make_second(rev_after_first), &mut elapsed, |_| 27)
            .expect_err("zero elapsed millis must stop");
        assert!(matches!(
            err,
            CommitFailure::Stopped(ReaderError::BudgetExceeded {
                dimension: BudgetDimension::ElapsedMillis,
                ..
            })
        ));
        assert_eq!(ledger.committed(), committed_after_first.as_slice());
        assert_eq!(ledger.text(), Some(text_after_first.as_str()));
        assert_eq!(ledger.live_derived(), derived_after_first.as_slice());
        assert_eq!(elapsed.usage().output_bytes, 0);

        // 4. Conflict (2nd edit collides with already-committed first_method) fails BEFORE
        //    charging OutputBytes and leaves first_committed intact.
        let conflicting = CandidatePlan {
            channel: ProjectionKind::AssertStatement,
            primary: Declaration::Method {
                id: second_method.clone(),
                index: 1,
            },
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits: vec![
                write(method_body(&second_method, 1), "second-body"),
                write(method_body(&first_method, 0), "collision"),
            ],
            placement: Placement::MemberSlots,
            require_closed_uses: false,
        };
        let mut fresh_budget = Budget::new(generous(1 << 16));
        let err = ledger
            .commit_with_budget(conflicting, &mut fresh_budget, |_| 100)
            .expect_err("conflicting second edit must reject whole candidate");
        assert!(matches!(
            err,
            CommitFailure::Conflict(conflict) if matches!(*conflict, Conflict::SameSlotWrite { .. })
        ));
        assert_eq!(fresh_budget.usage().output_bytes, 0);
        assert_eq!(ledger.committed(), committed_after_first.as_slice());
        assert_eq!(ledger.text(), Some(text_after_first.as_str()));
        assert_eq!(ledger.live_derived(), derived_after_first.as_slice());
        assert_eq!(first_committed.receipt.id, CommitId(0));

        // 5. After all rollbacks, the second candidate can still commit cleanly with exact budget.
        let mut exact = Budget::new(generous(27));
        let second_committed = ledger
            .commit_with_budget(make_second(rev_after_first), &mut exact, |_| 27)
            .expect("exact OutputBytes commits second candidate after rollbacks");
        assert_eq!(second_committed.receipt.id, CommitId(1));
        assert_eq!(exact.usage().output_bytes, 27);
        assert_eq!(ledger.committed().len(), 2);
        assert!(ledger.text().unwrap().contains("return 10;"));
        assert!(ledger.text().unwrap().contains("return 20;"));
    }
}
