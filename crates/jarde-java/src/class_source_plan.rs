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
//! byte is produced: a splice's `old` range must sit in bounds and on UTF-8 character boundaries
//! of the bound text, one candidate's own edits must not overlap (adjacent ranges and endpoint
//! insertions are legal), and an [`Placement::Assembly`] must prove every byte outside its
//! [`PairedSpan`]s is verbatim. Derived spans the candidate places — replacement-local ones are
//! translated, whole-text ones are validated — land in exact final coordinates, and every derived
//! span a prior commit left behind is relocated through the same edits or dropped when the
//! candidate replaced the bytes it was proven against.

use std::collections::HashMap;
use std::ops::Range;

use jarde_reader::model::{PhysicalDefinitionId, PhysicalMemberId, PhysicalMethodId};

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
    /// Replaying a declared body over a verified declaration-only result on the same method.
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
    /// Whether this contract may compose over an existing owner of exactly this slot kind.
    fn composes_over(self, existing: &SlotKey) -> bool {
        matches!(
            (self, existing),
            (
                CompositionContract::FieldInitializerAppend,
                SlotKey::FieldDeclaration(_)
            ) | (
                CompositionContract::DeclaredBodyOverDeclaration,
                SlotKey::MethodBody(_)
            ) | (
                CompositionContract::FoldRespellEmission,
                SlotKey::MethodDeclaration(_) | SlotKey::MethodBody(_)
            ) | (
                CompositionContract::BaselineFallbackSelection,
                SlotKey::UnitForm(_) | SlotKey::MethodBody(_)
            ) | (
                CompositionContract::OverrideAnnotationPrepend,
                SlotKey::MethodDeclaration(_)
            )
        )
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
    /// One derived span the assembly placed: its kind and physical anchors. The byte range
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
        anchor: MemberFamilyPhysicalAnchor,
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

/// One text replacement: `old` is a byte range of the bound base text, `replacement` the bytes
/// that take its place, and `derived` the derived spans the replacement itself created, stated in
/// replacement-local bytes (`0..replacement.len()`), which the engine translates into final
/// class-text coordinates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Splice {
    pub old: Range<usize>,
    pub replacement: String,
    pub derived: Vec<MemberFamilyDerivedProjection>,
}

/// One paired span of an assembled text: `old` is what the base text had there, `new` is where
/// the assembly's text now carries the result. Everything outside the paired spans must be
/// byte-for-byte verbatim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairedSpan {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// How the candidate's claims reach the text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Placement {
    /// First-pass member slots, before any text exists to edit.
    MemberSlots,
    /// Splices over the bound base text. The top-level `derived` spans are stated directly in
    /// the post-edit coordinates of the text the splices produce; replacement-local ones ride on
    /// each [`Splice`].
    Splices {
        base: TextRevision,
        edits: Vec<Splice>,
        derived: Vec<MemberFamilyDerivedProjection>,
    },
    /// An already-assembled text with its paired spans over the base. Every byte outside `edits`
    /// is checked verbatim against the base.
    Assembly {
        base: TextRevision,
        text: String,
        edits: Vec<PairedSpan>,
        derived: Vec<MemberFamilyDerivedProjection>,
    },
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
    text_revision_after: Option<TextRevision>,
}

/// The ownership ledger of one class's finite modification plan.
///
/// The ledger stores receipts (never payloads) plus three claim tables: slot ownership, hidden
/// declarations, and the derived spans currently alive in the text. Every check is a point lookup
/// against those tables or a scan over the receipt vector in commit order, so the conflicts it
/// reports are deterministic.
#[derive(Default)]
pub struct ClassModificationPlan {
    committed: Vec<Receipt>,
    slot_owners: HashMap<SlotKey, SlotOwner>,
    hidden: HashMap<DeclarationKey, HiddenOwner>,
    text: Option<String>,
    text_revision: Option<TextRevision>,
    live_derived: Vec<(CommitId, MemberFamilyDerivedProjection)>,
    next_commit_id: u64,
    next_generation: u64,
}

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

    /// Checks one candidate against the ledger and computes everything a commit would record,
    /// without touching the ledger: the dry run [`ClassModificationPlan::commit`] applies.
    pub fn validate<P>(&self, candidate: &CandidatePlan<P>) -> Result<ValidatedPlan, Conflict> {
        let channel = candidate.channel;

        if candidate.require_closed_uses {
            if let RelatedUses::Incomplete { reason, .. } = &candidate.uses {
                return Err(Conflict::IncompleteUseClosure {
                    candidate: channel,
                    reason: reason.clone(),
                });
            }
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
                        let composes = compose.is_some_and(|contract| contract.composes_over(&key));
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
                            if let Dependency::SourceSpellingPreserved(claimed) = dependency {
                                if claimed.key() == key {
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
                            if let Dependency::SourceDeclarationVisible(claimed) = dependency {
                                if claimed.key() == key {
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
        }
        self.committed.push(validated.receipt.clone());
        self.next_commit_id += 1;

        Ok(CommittedCandidate {
            receipt: validated.receipt,
            edits: candidate.edits,
            new_text: validated.new_text,
            placed_derived: validated.placed_derived,
            relocated_prior_derived: validated.relocated_prior_derived,
        })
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
                text_revision_after: None,
            }),
            Placement::Splices {
                base,
                edits,
                derived,
            } => {
                let bound = self
                    .text_revision
                    .ok_or(Conflict::TextNotBound { candidate })?;
                if *base != bound {
                    return Err(Conflict::StaleTextRevision {
                        candidate,
                        expected: bound,
                        actual: *base,
                    });
                }
                let base_text = self
                    .text
                    .as_deref()
                    .expect("a bound text revision always carries its text");
                for edit in edits {
                    if !valid_range(&edit.old, base_text) {
                        return Err(Conflict::InvalidByteRange {
                            candidate,
                            start: edit.old.start,
                            end: edit.old.end,
                            text_len: base_text.len(),
                        });
                    }
                }
                if let Some((first, second)) = overlapping_pair(edits.iter().map(|edit| &edit.old))
                {
                    return Err(Conflict::OverlappingTextEdit {
                        candidate,
                        first,
                        second,
                    });
                }

                // Apply from the last range backwards, so earlier ranges are undisturbed; the
                // ranges are disjoint and sorted, so this reproduces the concatenation order.
                let mut order: Vec<&Splice> = edits.iter().collect();
                order.sort_by_key(|edit| (edit.old.start, edit.old.end));
                let mut new_text = base_text.to_string();
                for edit in order.iter().rev() {
                    new_text.replace_range(edit.old.clone(), &edit.replacement);
                }

                // The candidate's own derived spans, in final coordinates: replacement-local
                // ones translate to their replacement's final start, whole-text ones are taken
                // as stated.
                let mut placed = Vec::new();
                let mut offset: isize = 0;
                for edit in &order {
                    let final_start = edit.old.start as isize + offset;
                    for local in &edit.derived {
                        placed.push(MemberFamilyDerivedProjection {
                            kind: local.kind,
                            start: (final_start + local.start as isize) as usize,
                            end: (final_start + local.end as isize) as usize,
                            anchors: local.anchors.clone(),
                        });
                    }
                    offset +=
                        edit.replacement.len() as isize - (edit.old.end - edit.old.start) as isize;
                }
                placed.extend(derived.iter().cloned());
                for projection in &placed {
                    if !valid_range(&(projection.start..projection.end), &new_text) {
                        return Err(Conflict::InvalidDerivedRange {
                            candidate,
                            start: projection.start,
                            end: projection.end,
                            text_len: new_text.len(),
                        });
                    }
                }

                let applied: Vec<AppliedEdit> = order
                    .iter()
                    .map(|edit| AppliedEdit {
                        old: edit.old.clone(),
                        new_len: edit.replacement.len(),
                    })
                    .collect();
                let relocated = self.relocate_live_derived(&applied);
                let text_revision_after = TextRevision::for_text(self.next_generation, &new_text);
                Ok(PlacementOutcome {
                    new_text: Some(new_text),
                    placed_derived: placed,
                    relocated_prior_derived: relocated,
                    text_revision_after: Some(text_revision_after),
                })
            }
            Placement::Assembly {
                base,
                text,
                edits,
                derived,
            } => {
                let bound = self
                    .text_revision
                    .ok_or(Conflict::TextNotBound { candidate })?;
                if *base != bound {
                    return Err(Conflict::StaleTextRevision {
                        candidate,
                        expected: bound,
                        actual: *base,
                    });
                }
                let base_text = self
                    .text
                    .as_deref()
                    .expect("a bound text revision always carries its text");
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
                if let Some((first, second)) = overlapping_pair(edits.iter().map(|span| &span.old))
                {
                    return Err(Conflict::OverlappingTextEdit {
                        candidate,
                        first,
                        second,
                    });
                }

                // Every byte outside the paired spans must be verbatim: compare the gap before
                // each span, between consecutive spans, and after the last one.
                let mut sorted: Vec<&PairedSpan> = edits.iter().collect();
                sorted.sort_by_key(|span| (span.old.start, span.old.end));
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
                    if let Some(error) = gap(old_cursor..span.old.start, new_cursor..span.new.start)
                    {
                        return Err(error);
                    }
                    old_cursor = span.old.end;
                    new_cursor = span.new.end;
                }
                if let Some(error) = gap(old_cursor..base_text.len(), new_cursor..text.len()) {
                    return Err(error);
                }

                for projection in derived {
                    if !valid_range(&(projection.start..projection.end), text) {
                        return Err(Conflict::InvalidDerivedRange {
                            candidate,
                            start: projection.start,
                            end: projection.end,
                            text_len: text.len(),
                        });
                    }
                }

                let applied: Vec<AppliedEdit> = sorted
                    .iter()
                    .map(|span| AppliedEdit {
                        old: span.old.clone(),
                        new_len: span.new.len(),
                    })
                    .collect();
                let relocated = self.relocate_live_derived(&applied);
                let text_revision_after = TextRevision::for_text(self.next_generation, text);
                Ok(PlacementOutcome {
                    new_text: Some(text.clone()),
                    placed_derived: derived.clone(),
                    relocated_prior_derived: relocated,
                    text_revision_after: Some(text_revision_after),
                })
            }
        }
    }

    /// Relocates every live derived span through one candidate's applied edits. A span whose
    /// bytes the candidate replaced is dropped: those bytes need an explicit new origin, which
    /// the candidate owes as one of its own placed spans.
    fn relocate_live_derived(
        &self,
        edits: &[AppliedEdit],
    ) -> Vec<(CommitId, MemberFamilyDerivedProjection)> {
        self.live_derived
            .iter()
            .filter_map(|(commit, projection)| {
                relocate(&(projection.start..projection.end), edits).map(|range| {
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

/// Relocates one carried byte range through splice edits, answering `None` when an edit replaced
/// bytes inside the range — those bytes need an explicit new origin.
pub fn relocate_range(range: &Range<usize>, edits: &[Splice]) -> Option<Range<usize>> {
    let applied: Vec<AppliedEdit> = edits
        .iter()
        .map(|edit| AppliedEdit {
            old: edit.old.clone(),
            new_len: edit.replacement.len(),
        })
        .collect();
    relocate(range, &applied)
}

/// The relocation rule, exactly: an edit wholly before the carried range shifts both edges by its
/// delta (an insertion at the range's own start counts as before); an edit wholly after it leaves
/// the range alone; a zero-length insertion strictly inside a non-empty range grows its end; any
/// other edit replaces bytes the range was proven against and invalidates it. An empty carried
/// range at an insertion point shifts with the insertion. All arithmetic is UTF-8 byte offsets.
fn relocate(range: &Range<usize>, edits: &[AppliedEdit]) -> Option<Range<usize>> {
    let mut start = range.start;
    let mut end = range.end;
    for edit in edits {
        let delta = edit.new_len as isize - (edit.old.end - edit.old.start) as isize;
        if edit.old.end <= start {
            start = (start as isize + delta) as usize;
            end = (end as isize + delta) as usize;
        } else if edit.old.start >= end {
            // wholly after the carried range
        } else if edit.old.start == edit.old.end {
            end = (end as isize + delta) as usize;
        } else {
            return None;
        }
    }
    Some(start..end)
}

/// The tight changed region between two whole-unit renderings.
///
/// The prefix and suffix are the longest common UTF-8 byte runs that also land on character
/// boundaries of both strings, and `prefix + suffix` never exceeds the shorter length. Identical
/// texts produce no span: an assembly with nothing outside the verbatim gaps is the whole text.
pub fn paired_spans_for_assembly(old: &str, new: &str) -> Vec<PairedSpan> {
    if old == new {
        return Vec::new();
    }
    let old_bytes = old.as_bytes();
    let new_bytes = new.as_bytes();
    let limit = old.len().min(new.len());
    let mut prefix = 0;
    while prefix < limit && old_bytes[prefix] == new_bytes[prefix] {
        prefix += 1;
    }
    while prefix > 0 && !(old.is_char_boundary(prefix) && new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let mut suffix = 0;
    while suffix < limit - prefix
        && old_bytes[old.len() - 1 - suffix] == new_bytes[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while suffix > 0
        && !(old.is_char_boundary(old.len() - suffix) && new.is_char_boundary(new.len() - suffix))
    {
        suffix -= 1;
    }
    vec![PairedSpan {
        old: prefix..old.len() - suffix,
        new: prefix..new.len() - suffix,
    }]
}

/// Whether one half-open byte range fits `text` and cuts it only at UTF-8 character boundaries.
fn valid_range(range: &Range<usize>, text: &str) -> bool {
    range.start <= range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end)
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

/// Finds the first colliding pair among one candidate's own edit ranges, in sorted order.
fn overlapping_pair<'a, I>(ranges: I) -> Option<(Range<usize>, Range<usize>)>
where
    I: IntoIterator<Item = &'a Range<usize>>,
{
    let mut sorted: Vec<Range<usize>> = ranges.into_iter().cloned().collect();
    sorted.sort_by_key(|range| (range.start, range.end));
    for pair in sorted.windows(2) {
        if ranges_conflict(&pair[0], &pair[1]) {
            return Some((pair[0].clone(), pair[1].clone()));
        }
    }
    None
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

    fn splice_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        edits: Vec<Splice>,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            placement: Placement::Splices {
                base,
                edits,
                derived,
            },
            ..plan(channel, primary, Vec::new())
        }
    }

    fn assembly_plan(
        channel: ProjectionKind,
        primary: Declaration,
        base: TextRevision,
        text: String,
        edits: Vec<PairedSpan>,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> CandidatePlan<String> {
        CandidatePlan {
            placement: Placement::Assembly {
                base,
                text,
                edits,
                derived,
            },
            ..plan(channel, primary, Vec::new())
        }
    }

    fn splice(old: Range<usize>, replacement: &str) -> Splice {
        Splice {
            old,
            replacement: replacement.to_string(),
            derived: Vec::new(),
        }
    }

    fn splice_with_derived(
        old: Range<usize>,
        replacement: &str,
        derived: Vec<MemberFamilyDerivedProjection>,
    ) -> Splice {
        Splice {
            old,
            replacement: replacement.to_string(),
            derived,
        }
    }

    fn paired(old: Range<usize>, new: Range<usize>) -> PairedSpan {
        PairedSpan { old, new }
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
            .commit(plan_with(
                ProjectionKind::GenericCallComponent,
                class_declaration(&definition),
                Vec::new(),
                vec![Dependency::SourceDeclarationVisible(method_target.clone())],
            ))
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

        // DeclaredBodyOverDeclaration replays a declared body over a declaration-only body slot.
        let mut bodies = ClassModificationPlan::new();
        bodies
            .commit(plan(
                ProjectionKind::EnumSwitch,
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
            .commit(splice_plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                stale,
                Vec::new(),
                Vec::new(),
            ))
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
            .commit(splice_plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                first,
                Vec::new(),
                Vec::new(),
            ))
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
    fn member_slots_commits_without_text_and_splices_refuse_until_bound() {
        let definition = definition("Unbound");
        let mut ledger = ClassModificationPlan::new();

        ledger
            .commit(plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                Vec::new(),
            ))
            .expect("member slots precede text assembly");
        assert_eq!(ledger.text(), None);

        let error = ledger
            .commit(splice_plan(
                ProjectionKind::StaticInitializer,
                class_declaration(&definition),
                TextRevision::for_text(0, ""),
                Vec::new(),
                Vec::new(),
            ))
            .expect_err("no text is bound yet");
        assert_eq!(
            error,
            Conflict::TextNotBound {
                candidate: ProjectionKind::StaticInitializer,
            }
        );
    }

    #[test]
    fn splice_ranges_must_be_in_bounds_and_on_char_boundaries() {
        let definition = definition("ByteRanges");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("class T {}");

        let error = ledger
            .commit(splice_plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                bound,
                vec![splice(8..16, "x")],
                Vec::new(),
            ))
            .expect_err("the range runs past the text");
        assert_eq!(
            error,
            Conflict::InvalidByteRange {
                candidate: ProjectionKind::EnumSwitch,
                start: 8,
                end: 16,
                text_len: 10,
            }
        );

        let error = ledger
            .commit(splice_plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                bound,
                vec![splice(5..2, "x")],
                Vec::new(),
            ))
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
        let bound = supplementary.bind_text("a😀b");
        let error = supplementary
            .commit(splice_plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                bound,
                vec![splice(3..4, "x")],
                Vec::new(),
            ))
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
    fn a_candidates_own_splices_may_not_overlap() {
        let definition = definition("Overlap");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("0123456789");

        let cases = [
            // Two non-empty ranges that overlap in their interiors.
            (vec![splice(0..4, "A"), splice(2..6, "B")], (0..4, 2..6)),
            // Two zero-length insertions at one offset.
            (vec![splice(4..4, "A"), splice(4..4, "B")], (4..4, 4..4)),
            // A zero-length insertion strictly inside a replaced range.
            (vec![splice(0..8, "A"), splice(3..3, "B")], (0..8, 3..3)),
        ];
        for (edits, (first, second)) in cases {
            let error = ledger
                .commit(splice_plan(
                    ProjectionKind::EnumSwitch,
                    class_declaration(&definition),
                    bound,
                    edits,
                    Vec::new(),
                ))
                .expect_err("the candidate's own edits collide");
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
        let bound = ledger.bind_text("abcdefgh");

        let committed = ledger
            .commit(splice_plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                bound,
                vec![splice(0..4, "WWWW"), splice(4..8, "XXXX")],
                Vec::new(),
            ))
            .expect("adjacent ranges apply cleanly");
        assert_eq!(committed.new_text.as_deref(), Some("WWWWXXXX"));

        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("abcdefgh");
        let committed = ledger
            .commit(splice_plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                bound,
                vec![splice(0..4, "ABCD"), splice(4..4, "++")],
                Vec::new(),
            ))
            .expect("an insertion at the replacement's end is ordered, not conflicting");
        assert_eq!(committed.new_text.as_deref(), Some("ABCD++efgh"));
    }

    #[test]
    fn an_assembly_may_not_mutate_bytes_outside_its_paired_spans() {
        let definition = definition("Tampered");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("Hello, world!");

        let error = ledger
            .commit(assembly_plan(
                ProjectionKind::MemberFold,
                class_declaration(&definition),
                bound,
                "Hello? WORLD!".to_string(),
                vec![paired(7..12, 7..12)],
                Vec::new(),
            ))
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
    fn an_honest_assembly_is_accepted_verbatim() {
        let definition = definition("Honest");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("Hello, world!");

        let committed = ledger
            .commit(assembly_plan(
                ProjectionKind::MemberFold,
                class_declaration(&definition),
                bound,
                "Hello, WORLD!!".to_string(),
                vec![paired(7..12, 7..13)],
                Vec::new(),
            ))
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
    fn two_successive_splices_carry_supplementary_utf8_and_relocate_derived_spans() {
        let definition = definition("Supplementary");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("class A {\n    int x = 1;\n}\n");

        // First commit: a comment with a 4-byte emoji above the field. The emoji's span rides
        // on the replacement in replacement-local bytes; the field's span is stated directly in
        // the post-edit coordinates of the text the splice produces.
        let first = ledger
            .commit(splice_plan(
                ProjectionKind::IntegerConstantNames,
                class_declaration(&definition),
                bound,
                vec![splice_with_derived(
                    10..10,
                    "    // 😀 π\n",
                    vec![derived_span(
                        MemberFamilyDerivedKind::HiddenCaptureWrite,
                        7,
                        11,
                    )],
                )],
                vec![derived_span(
                    MemberFamilyDerivedKind::IntegerConstantName,
                    29,
                    39,
                )],
            ))
            .expect("the comment splice commits");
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
            "the replacement-local span lands on the emoji"
        );
        assert_eq!(
            &after_first[29..39],
            "int x = 1;",
            "the whole-text span lands on the field"
        );

        // Second commit: insert a line carrying the supplementary character 𐐷 before the field.
        // Every derived span of the first commit relocates through the insertion or is reported.
        let second = ledger
            .commit(splice_plan(
                ProjectionKind::MemberFold,
                class_declaration(&definition),
                ledger.text_revision().expect("the ledger holds text"),
                vec![splice_with_derived(
                    25..25,
                    "    int 𐐷 = 5;\n",
                    vec![derived_span(
                        MemberFamilyDerivedKind::MemberGenericSignature,
                        8,
                        12,
                    )],
                )],
                Vec::new(),
            ))
            .expect("the supplementary splice commits");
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
    fn derived_spans_must_land_on_the_final_text() {
        let definition = definition("DerivedRange");
        let mut ledger = ClassModificationPlan::new();
        let bound = ledger.bind_text("abc");

        let error = ledger
            .commit(splice_plan(
                ProjectionKind::EnumSwitch,
                class_declaration(&definition),
                bound,
                Vec::new(),
                vec![derived_span(MemberFamilyDerivedKind::OuterSuperCall, 1, 9)],
            ))
            .expect_err("the whole-text span runs past the produced text");
        assert_eq!(
            error,
            Conflict::InvalidDerivedRange {
                candidate: ProjectionKind::EnumSwitch,
                start: 1,
                end: 9,
                text_len: 3,
            }
        );

        // A replacement-local span that cuts a supplementary character in its replacement lands
        // off a character boundary in the final text.
        let error = ledger
            .commit(splice_plan(
                ProjectionKind::DoubleBrace,
                class_declaration(&definition),
                bound,
                vec![splice_with_derived(
                    1..1,
                    "a😀b",
                    vec![derived_span(
                        MemberFamilyDerivedKind::HiddenOuterSuperBridge,
                        2,
                        3,
                    )],
                )],
                Vec::new(),
            ))
            .expect_err("local bytes 2..3 cut the emoji in two");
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
            .commit(plan(
                ProjectionKind::EnumSwitch,
                Declaration::Method {
                    id: method.clone(),
                    index: 0,
                },
                vec![write(method_body(&method, 0), "body")],
            ))
            .expect("the member-slot commit populates the claim tables");
        ledger
            .commit(splice_plan(
                ProjectionKind::IntegerConstantNames,
                class_declaration(&definition),
                ledger.text_revision().expect("the text is bound"),
                vec![splice_with_derived(
                    2..2,
                    "XY",
                    vec![derived_span(
                        MemberFamilyDerivedKind::IntegerConstantName,
                        0,
                        1,
                    )],
                )],
                vec![derived_span(
                    MemberFamilyDerivedKind::MemberClassDeclaration,
                    5,
                    7,
                )],
            ))
            .expect("the splice commit populates text and derived spans");

        let committed = ledger.committed().to_vec();
        let live = ledger.live_derived().to_vec();
        let text = ledger.text().unwrap().to_string();

        // The candidate passes every ownership check — its compose would transfer the slot —
        // and only fails deep inside text validation. Atomicity means none of that sticks.
        let failing = CandidatePlan {
            edits: vec![write_composed(
                method_body(&method, 0),
                "composed body",
                CompositionContract::DeclaredBodyOverDeclaration,
            )],
            placement: Placement::Splices {
                base: ledger.text_revision().expect("the text is bound"),
                edits: vec![splice(0..4, "AAAA"), splice(2..6, "BBBB")],
                derived: Vec::new(),
            },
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
            .expect_err("the candidate's own splices overlap");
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
                existing_channel: ProjectionKind::EnumSwitch,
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
        let at = |start: usize, end: usize, replacement: &str| splice(start..end, replacement);

        // An insertion right before the method declaration at 10..20 shifts the whole range.
        assert_eq!(
            relocate_range(&(10..20), &[at(10, 10, "@Override\n")]),
            Some(20..30)
        );
        // An insertion right after the range leaves it alone.
        assert_eq!(relocate_range(&(10..20), &[at(20, 20, "}")]), Some(10..20));
        // An insertion strictly inside the range grows its end.
        assert_eq!(relocate_range(&(10..20), &[at(15, 15, "xx")]), Some(10..22));
        // A replacement wholly before shifts both edges by its delta.
        assert_eq!(
            relocate_range(&(10..20), &[at(0, 4, "longer!")]),
            Some(13..23)
        );
        // A replacement wholly after leaves the range alone.
        assert_eq!(relocate_range(&(10..20), &[at(20, 24, "x")]), Some(10..20));
        // A replacement overlapping the range invalidates it: those bytes need a new origin.
        assert_eq!(relocate_range(&(10..20), &[at(8, 12, "zz")]), None);
        // An empty carried range at the insertion point shifts with the insertion.
        assert_eq!(relocate_range(&(10..10), &[at(10, 10, "ab")]), Some(12..12));
        // Byte offsets are UTF-8 bytes: a 4-byte character before the range shifts it by 4.
        assert_eq!(relocate_range(&(5..9), &[at(0, 0, "𐐷")]), Some(9..13));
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
    fn paired_spans_keep_only_the_tight_character_boundary_change() {
        assert!(paired_spans_for_assembly("class T {}", "class T {}").is_empty());
        let spans = paired_spans_for_assembly("class T { int a; }", "class T { int b; }");
        assert_eq!(spans.len(), 1);
        assert_eq!(&"class T { int a; }"[spans[0].old.clone()], "a");
        assert_eq!(&"class T { int b; }"[spans[0].new.clone()], "b");
        let emoji = paired_spans_for_assembly("a😀b", "a😁b");
        assert_eq!(emoji.len(), 1);
        assert!("a😀b".is_char_boundary(emoji[0].old.start));
        assert!("a😀b".is_char_boundary(emoji[0].old.end));
        assert_eq!(&"a😀b"[emoji[0].old.clone()], "😀");
        assert_eq!(&"a😁b"[emoji[0].new.clone()], "😁");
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
            .commit(plan(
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
}
