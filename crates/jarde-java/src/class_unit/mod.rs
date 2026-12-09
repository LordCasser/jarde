//! Working state for one class source recovery.

pub mod channels;
pub mod commit;
pub mod driver;
pub mod model;
pub mod plan;
pub mod sidecars;
pub mod source_model;

pub use model::{
    ClassSourceMap, ClassSourceMapGap, ClassSourceMapGapKind, ClassSourceMapState,
    ClassSourceMetadataKind, ClassSourceMetadataOrigin, FoldedRecordCustomConstructor,
    FoldedRecordUnit, MaterializedClassSourceMap, WrittenRoot,
};

pub use crate::emit::writer::{
    ClassWriteError, RootBodyPosition, RootClassHeader, RootClassUnit, append_declaration_pair,
    append_nested_class, render_narrow_member_unit, source_stop_code, write_nested_annotation,
    write_nested_enum, write_proved_record, write_proved_record_with_members, write_root_class,
    write_root_class_budgeted,
};

use jarde_reader::model::{
    JvmBytes, MemberKey, PhysicalDefinitionId, PhysicalMemberId, PhysicalMethodId,
};
use jarde_reader::signature::ClassSignatureErasureProof;

use crate::generic_source_proof::SameClassGenericMethodBodyProof;
use crate::report::GenericReturnCandidate;
use crate::source_proof::{EnumConstructorSourceTail, ProvedOrdinaryEnumConstantGroup};

/// The generic-`Signature` disposition of one physical method's source.
///
/// `Physical` is the default: no declaration attempt completed, so the member reads as its raw
/// physical descriptor (absent, unattempted or deferred alike). `Refused` keeps the raw
/// declaration with the projection's refusal note. `Projected` holds a committed or staged generic
/// declaration. The three states are mutually exclusive: exactly one applies to a method at a time.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GenericSignatureDisposition {
    #[default]
    Physical,
    Refused,
    Projected,
}

impl GenericSignatureDisposition {
    pub fn is_projected(self) -> bool {
        self == Self::Projected
    }

    pub fn is_refused(self) -> bool {
        self == Self::Refused
    }
}

/// The enum-constructor `Signature` fact of one physical method.
///
/// `Recognized` states only that the parsed `Signature` names one source-visible enum constructor
/// shape. It does not state that the ordinary declaration was written: the ordinary projection can
/// still fail on the method's flags, names, attributes or body. `ErasureRefused` additionally
/// records the one refusal this fact owns — an ordinary physical-descriptor projection that
/// refused the recognized source tail only because the VM-injected name and ordinal make the
/// descriptor longer than the source one. A method whose `Signature` names no such tail has no
/// fact at all, which reads the same as the old `Unrecognized`/`false` pair.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EnumConstructorSignature(EnumConstructorSignatureState);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum EnumConstructorSignatureState {
    #[default]
    Unrecognized,
    /// The `Signature` names one source tail. This states the parsed shape only: whether the
    /// ordinary projection published a source method is a separate question this fact does not
    /// answer.
    Recognized(EnumConstructorSourceTail),
    ErasureRefused(EnumConstructorSourceTail),
}

impl EnumConstructorSignature {
    /// The fact a parsed `Signature` states. `Unrecognized` states no fact.
    pub fn recognized(tail: EnumConstructorSourceTail) -> Self {
        match tail {
            EnumConstructorSourceTail::Unrecognized => Self::default(),
            tail => Self(EnumConstructorSignatureState::Recognized(tail)),
        }
    }

    /// Mark the recognized tail's ordinary descriptor projection as refused only by the
    /// VM-injected name and ordinal. A method with no fact keeps none.
    pub fn refuse_special_erasure(self) -> Self {
        match self.0 {
            EnumConstructorSignatureState::Recognized(tail) => {
                Self(EnumConstructorSignatureState::ErasureRefused(tail))
            }
            state => Self(state),
        }
    }

    /// The source tail this fact carries, `Unrecognized` when it carries none.
    pub fn source_tail(self) -> EnumConstructorSourceTail {
        match self.0 {
            EnumConstructorSignatureState::Unrecognized => EnumConstructorSourceTail::Unrecognized,
            EnumConstructorSignatureState::Recognized(tail)
            | EnumConstructorSignatureState::ErasureRefused(tail) => tail,
        }
    }

    /// Whether the recognized tail's ordinary descriptor projection refused for the VM-injected
    /// name and ordinal.
    pub fn erasure_refused(self) -> bool {
        matches!(self.0, EnumConstructorSignatureState::ErasureRefused(_))
    }
}

/// The enum-constructor `Signature` facts of one class, sparse by physical method table row.
///
/// Only constructors whose `Signature` names a recognized source tail are retained; every other
/// row reads back the absent fact. A row is its method-table index **and** its full physical
/// identity: two rows that repeat one raw name and descriptor own separate facts, and a row of
/// another physical table at the same index is neither read nor overwritten by this class. The
/// facts are request-local: the ordinary member projection records them as it runs, this class's
/// enum proofs read them back, and a nested enum child hands its own collection over with its
/// ordinary group.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EnumConstructorSignatures {
    facts: std::collections::BTreeMap<u64, (PhysicalMethodId, EnumConstructorSignature)>,
}

impl EnumConstructorSignatures {
    /// Record one physical method table row's fact; the absent fact removes an earlier one.
    ///
    /// A row that another physical identity already owns at this index is left untouched in both
    /// directions, so a repeated raw name/descriptor row can neither overwrite nor clear it.
    pub fn record(
        &mut self,
        method: &PhysicalMethodId,
        index: u64,
        signature: EnumConstructorSignature,
    ) {
        match self.facts.entry(index) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get().0 != *method {
                    return;
                }
                match signature.0 {
                    EnumConstructorSignatureState::Unrecognized => {
                        entry.remove();
                    }
                    _ => entry.get_mut().1 = signature,
                }
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                if signature.0 != EnumConstructorSignatureState::Unrecognized {
                    entry.insert((method.clone(), signature));
                }
            }
        }
    }

    /// One physical method table row's fact, or the absent fact when none was recorded.
    pub fn of(&self, method: &PhysicalMethodId, index: u64) -> EnumConstructorSignature {
        self.facts
            .get(&index)
            .filter(|(id, _)| id == method)
            .map_or_else(EnumConstructorSignature::default, |(_, signature)| {
                *signature
            })
    }
}

/// The exact same-run generic return candidates of one class, sparse by physical method table row.
///
/// The class whose member runs produced a candidate owns it; readers only borrow. A row is its
/// method-table index **and** its full physical identity, so repeated raw rows and other physical
/// tables at the same index never share evidence. A prepared narrow family hands its child's
/// collection on with the child.
#[derive(Default)]
pub struct GenericReturnCandidates {
    candidates: std::collections::BTreeMap<u64, (PhysicalMethodId, GenericReturnCandidate)>,
}

impl GenericReturnCandidates {
    /// Record one published physical method table row's candidate. Another physical identity at
    /// the same index is left untouched in both directions.
    pub fn record(
        &mut self,
        method: &PhysicalMethodId,
        index: u64,
        candidate: GenericReturnCandidate,
    ) {
        match self.candidates.entry(index) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get().0 == *method {
                    entry.get_mut().1 = candidate;
                }
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert((method.clone(), candidate));
            }
        }
    }

    /// This class's candidate for one physical method table row, if it recorded one.
    pub fn of(&self, method: &PhysicalMethodId, index: u64) -> Option<&GenericReturnCandidate> {
        self.candidates
            .get(&index)
            .filter(|(id, _)| id == method)
            .map(|(_, candidate)| candidate)
    }
}

/// The committed same-run generic method body proofs of one class, sparse by physical method table
/// row.
///
/// A row is its method-table index **and** the full physical identity the proof states in
/// `proof.method`, so a repeated raw row and another physical table at the same index never read
/// or overwrite this class's proof. Only a component that has committed installs one here: a
/// staged or rolled-back overlay keeps its tentative proof out of this collection.
#[derive(Default)]
pub struct GenericMethodBodyProofs {
    proofs: std::collections::BTreeMap<u64, SameClassGenericMethodBodyProof>,
}

impl GenericMethodBodyProofs {
    /// Install one committed physical method table row's proof, or clear that row's proof.
    ///
    /// The subject a write binds is the identity the proof itself states, so a proof of another
    /// physical method is a no-op in both directions and can neither replace nor clear this class's
    /// row. Another physical identity already at the same index is equally left untouched.
    pub fn record(
        &mut self,
        method: &PhysicalMethodId,
        index: u64,
        proof: Option<SameClassGenericMethodBodyProof>,
    ) {
        if proof.as_ref().is_some_and(|proof| proof.method != *method) {
            return;
        }
        match self.proofs.entry(index) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get().method != *method {
                    return;
                }
                match proof {
                    Some(proof) => *entry.get_mut() = proof,
                    None => {
                        entry.remove();
                    }
                }
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                if let Some(proof) = proof {
                    entry.insert(proof);
                }
            }
        }
    }

    /// This class's committed proof for one physical method table row, if it installed one.
    pub fn of(
        &self,
        method: &PhysicalMethodId,
        index: u64,
    ) -> Option<&SameClassGenericMethodBodyProof> {
        self.proofs
            .get(&index)
            .filter(|proof| proof.method == *method)
    }
}

/// The generic-`Signature` dispositions of one class's settled method rows, sparse by physical
/// method table row.
///
/// This map is the sole owner of a published row's disposition: a public method record never
/// carries one, and production code only borrows it by row. A pass decides a disposition in its
/// overlay's draft and records it here when it installs that overlay's source fields — a source
/// rollback installs its saved disposition too; only an overlay that is never installed keeps its
/// draft out of the map. A row is its method-table index **and**
/// its full physical identity, so repeated raw rows and other physical tables at the same index
/// never share a disposition. Only a non-default disposition occupies an entry.
#[derive(Default)]
pub struct GenericSignatureDispositions {
    dispositions: std::collections::BTreeMap<u64, (PhysicalMethodId, GenericSignatureDisposition)>,
}

impl GenericSignatureDispositions {
    /// Record one physical method table row's disposition; `Physical` removes an earlier one.
    /// A row another physical identity owns at this index is left untouched in both directions.
    pub fn record(
        &mut self,
        method: &PhysicalMethodId,
        index: u64,
        disposition: GenericSignatureDisposition,
    ) {
        match self.dispositions.entry(index) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get().0 != *method {
                    return;
                }
                match disposition {
                    GenericSignatureDisposition::Physical => {
                        entry.remove();
                    }
                    _ => entry.get_mut().1 = disposition,
                }
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                if disposition != GenericSignatureDisposition::Physical {
                    entry.insert((method.clone(), disposition));
                }
            }
        }
    }

    /// One physical method table row's disposition; an unrecorded or foreign row is `Physical`.
    pub fn of(&self, method: &PhysicalMethodId, index: u64) -> GenericSignatureDisposition {
        self.dispositions
            .get(&index)
            .filter(|(id, _)| id == method)
            .map_or(GenericSignatureDisposition::Physical, |(_, disposition)| {
                *disposition
            })
    }
}

/// One class's settled ordinary enum group together with the enum-constructor `Signature` facts of
/// its own method table rows. Reproducing that class's own source projection elsewhere (the
/// nested-enum replay) needs both.
pub struct PreparedOrdinaryEnumGroup {
    pub group: ProvedOrdinaryEnumConstantGroup,
    pub constructor_signatures: EnumConstructorSignatures,
}

/// One class's settled constant-body enum group carried into nested-enum replay.
pub struct PreparedBodyEnumGroup {
    pub projection: crate::class_unit::model::ClassSourceEnumProjectionTexts,
    pub constant_field_indices: Vec<u64>,
    pub initializer_method_index: u64,
    pub subclasses: Vec<PhysicalDefinitionId>,
}

/// Settled enum constant group eligible for nested-enum family replay.
pub enum PreparedNestedEnumGroup {
    Ordinary(PreparedOrdinaryEnumGroup),
    Body(PreparedBodyEnumGroup),
}

impl PreparedNestedEnumGroup {
    pub fn constant_field_indices(&self) -> Vec<u64> {
        match self {
            Self::Ordinary(ordinary) => ordinary
                .group
                .constants
                .iter()
                .map(|constant| constant.field_index)
                .collect(),
            Self::Body(body) => body.constant_field_indices.clone(),
        }
    }
}

#[derive(Default)]
pub struct ClassRecoveryWorkspace {
    pub integer_constant_candidates: Vec<IntegerConstantCandidate>,
    /// The class's own same-run generic return candidates; only this class's passes borrow them.
    pub generic_return_candidates: GenericReturnCandidates,
    /// The class's committed same-run generic method body proofs, sparse by physical method table
    /// row. A component installs its proof only when it commits, so a draft, refusal or rollback
    /// leaves the row exactly as it was. The declared-body replay reads a row's exact committed
    /// proof, and a committed replacement of that row overwrites or clears it.
    pub generic_method_body_proofs: GenericMethodBodyProofs,
    /// The class's per-row generic-`Signature` dispositions of its public method records. A
    /// member pass stores a row's draft disposition when it installs that row's source fields,
    /// and every reader of a published record reads the row back here.
    pub generic_signature_dispositions: GenericSignatureDispositions,
    /// The class's final proved enum constant group (ordinary or constant-body), moved out of its
    /// proof once that proof settled for nested-enum family replay of the owning request.
    pub nested_enum_group: Option<PreparedNestedEnumGroup>,
    /// The one class Signature header this unit published over its own report text, moved here
    /// once that publication settled instead of travelling on the declaration. It is empty
    /// exactly when this unit never published a header: an absent Signature, an unspellable one,
    /// or a projection that refused or stopped before its header was built. A stop or a refusal
    /// after a header was published keeps it — the scope it was proved against stays the one the
    /// unit's facts were admitted under, and the raw-parent fallback rewrites only the
    /// declaration line. The member passes of the owning request borrow the scope, and the fold
    /// that re-spells a nested child reads its type-parameter text; the class's own text already
    /// carries the header.
    pub generic_header: Option<ClassGenericHeader>,
    /// Proved Java 17+ sealed base and its permitted children, carried into static member fold so
    /// folded permitted children spell `Base.Child` in `permits`.
    pub sealed_base: Option<(
        channels::sealed_unit::ProvedSealedBase,
        Vec<channels::sealed_unit::ProvedSealedChild>,
    )>,
    /// Whether this physical class/interface was proved to be a `non-sealed` direct subtype of a
    /// `sealed` superclass or interface.
    pub non_sealed: bool,
    /// Proved static nested Java 17+ `record` carried from child preparation into the enclosing
    /// class's `MemberFold` emission.
    pub folded_record: Option<model::FoldedRecordUnit>,
    /// Exact `getstatic` table-read sites joined from same-run enum-switch candidates and retained
    /// until post-family folding settles on root class units.
    pub enum_switch_table_sites: Vec<EnumSwitchTableSite>,
}

/// Exact `getstatic` table-read site joined from one same-run enum-switch candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnumSwitchTableSite {
    pub member: PhysicalMethodId,
    pub switch_bci: u32,
    pub read_bci: u32,
    pub table_owner: JvmBytes,
    pub table_name: JvmBytes,
    pub table_bci: u32,
}

/// The class Signature header one class unit published: the proved erasure scope its members
/// were spelled against, and the type-parameter text its own header spelled.
///
/// Both travel together: a header is only ever published against the scope it was proved
/// with, so they are not separately optional.
#[derive(Debug)]
pub struct ClassGenericHeader {
    pub scope: ClassSignatureErasureProof,
    pub type_parameters: Option<String>,
}

/// A physical field whose exact integer ConstantValue is already spelled in its declaration.
pub struct IntegerConstantCandidate {
    pub field: PhysicalMemberId,
    pub index: u64,
    pub name: String,
    pub value: i32,
}

impl IntegerConstantCandidate {
    pub fn raw_name(&self) -> &[u8] {
        let MemberKey::Field { name, .. } = &self.field.member else {
            unreachable!("an integer constant candidate refers to a physical field")
        };
        &name.0
    }
}

pub(crate) fn error_code(error: &jarde_reader::error::Error) -> String {
    use jarde_reader::artifact::budget_dimension_code;
    use jarde_reader::error::Error;
    match error {
        Error::InvalidInput { code, .. } | Error::Unsupported { code, .. } => code.clone(),
        Error::BudgetExceeded { dimension, .. } => {
            format!("budget_exceeded_{}", budget_dimension_code(*dimension))
        }
        Error::Cancelled { .. } => "cancelled".to_owned(),
        Error::Io { operation, .. } => operation.clone(),
    }
}

pub(crate) fn stop_execution(
    error: &jarde_reader::error::Error,
    budget: &jarde_reader::budget::Budget,
) -> jarde_reader::model::ExecutionReport {
    use jarde_reader::error::Error;
    use jarde_reader::model::{ExecutionReport, TerminationReason};
    let usage = budget.usage();
    match error {
        Error::Cancelled { .. } => ExecutionReport::Cancelled { usage },
        Error::BudgetExceeded { dimension, .. } => ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: *dimension,
            },
            usage,
        },
        Error::Unsupported { code, .. } => ExecutionReport::Partial {
            reason: TerminationReason::Unsupported { code: code.clone() },
            usage,
        },
        Error::InvalidInput { code, .. }
        | Error::Io {
            operation: code, ..
        } => ExecutionReport::Failed {
            reason: TerminationReason::Error { code: code.clone() },
            usage,
        },
    }
}

fn stop_priority(execution: &jarde_reader::model::ExecutionReport) -> u8 {
    use jarde_reader::model::{ExecutionReport, TerminationReason};
    match execution {
        ExecutionReport::Complete { .. } => 0,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { .. },
            ..
        }
        | ExecutionReport::Failed {
            reason: TerminationReason::BudgetExceeded { .. },
            ..
        } => 3,
        ExecutionReport::Cancelled { .. } => 4,
        ExecutionReport::Failed { .. } => 2,
        ExecutionReport::Partial { .. } => 1,
    }
}

pub(crate) fn merge_execution(
    execution: &mut jarde_reader::model::ExecutionReport,
    incoming: jarde_reader::model::ExecutionReport,
) {
    if stop_priority(&incoming) > stop_priority(execution) {
        *execution = incoming;
    }
}

pub(crate) fn ends_the_request(execution: &jarde_reader::model::ExecutionReport) -> bool {
    use jarde_reader::model::{ExecutionReport, TerminationReason};
    match execution {
        ExecutionReport::Complete { .. } => false,
        ExecutionReport::Cancelled { .. } => true,
        ExecutionReport::Partial { reason, .. } | ExecutionReport::Failed { reason, .. } => {
            matches!(reason, TerminationReason::BudgetExceeded { .. })
        }
    }
}

pub(crate) fn stop_diagnostic(
    error: &jarde_reader::error::Error,
    provenance: Option<jarde_reader::model::Provenance>,
) -> jarde_reader::model::Diagnostic {
    use jarde_reader::error::Error;
    use jarde_reader::model::{Diagnostic, DiagnosticSeverity};
    Diagnostic {
        code: error_code(error),
        severity: if matches!(
            error,
            Error::InvalidInput { .. } | Error::Unsupported { .. }
        ) {
            DiagnosticSeverity::Error
        } else {
            DiagnosticSeverity::Warning
        },
        message: error.to_string(),
        provenance,
    }
}

pub(crate) fn definition_provenance(
    definition: &PhysicalDefinitionId,
) -> jarde_reader::model::Provenance {
    jarde_reader::model::Provenance {
        location: jarde_reader::model::Location::ClassOffset {
            definition: definition.clone(),
            offset: 0,
        },
    }
}

pub(crate) fn member_identity(
    definition: &PhysicalDefinitionId,
    member: &jarde_reader::classfile::MemberHeader,
) -> PhysicalMethodId {
    PhysicalMethodId {
        owner: definition.clone(),
        name: member.name.raw().clone(),
        descriptor: member.descriptor.raw().clone(),
    }
}

pub(crate) fn code_shell(
    member: &jarde_reader::classfile::MemberHeader,
) -> Option<&jarde_reader::classfile::AttributeShell> {
    member
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
}

/// Whether the selected environment states the Java 8 class-path runtime shape platform facts
/// assume: release 8, `parent_first` delegation, `class_path` module mode, and no external
/// override or runtime transformation.
pub fn java8_class_path_runtime(
    environment: &jarde_jvm::environment::ResolutionEnvironment,
) -> bool {
    use jarde_reader::view::{DelegationPolicy, ModuleMode, RuntimeUncertainty};
    environment.runtime.profile.java_release == 8
        && environment.runtime.load_domain.delegation == DelegationPolicy::ParentFirst
        && environment.runtime.load_domain.module_mode == ModuleMode::ClassPath
        && environment.runtime.load_domain.external_override == RuntimeUncertainty::None
        && environment.runtime.load_domain.runtime_transformation == RuntimeUncertainty::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };

    fn owner(digest: &str) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId("enum-constructor-rows".to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest(digest.to_owned()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn constructor(owner: PhysicalDefinitionId, index: u64) -> (PhysicalMethodId, u64) {
        (
            PhysicalMethodId {
                owner,
                name: JvmBytes(b"<init>".to_vec()),
                descriptor: JvmBytes(b"(I)V".to_vec()),
            },
            index,
        )
    }

    #[test]
    fn signature_dispositions_belong_to_their_own_physical_table_row() {
        let class = owner("signature-rows");
        let (row, first_index) = constructor(class.clone(), 3);
        let (_, second_index) = constructor(class.clone(), 5);
        let (foreign, foreign_index) = constructor(owner("other"), 3);
        let mut dispositions = GenericSignatureDispositions::default();
        assert_eq!(
            dispositions.of(&row, first_index),
            GenericSignatureDisposition::Physical
        );
        dispositions.record(&row, first_index, GenericSignatureDisposition::Refused);
        dispositions.record(&row, second_index, GenericSignatureDisposition::Projected);
        dispositions.record(
            &foreign,
            foreign_index,
            GenericSignatureDisposition::Projected,
        );
        assert_eq!(
            dispositions.of(&row, first_index),
            GenericSignatureDisposition::Refused,
            "a foreign row at the same index cannot overwrite this row"
        );
        assert_eq!(
            dispositions.of(&foreign, first_index),
            GenericSignatureDisposition::Physical,
            "a foreign identity reads none of this row"
        );
        assert_eq!(
            dispositions.of(&row, second_index),
            GenericSignatureDisposition::Projected,
            "the same raw identity at another index is another row"
        );
        dispositions.record(&foreign, first_index, GenericSignatureDisposition::Physical);
        assert_eq!(
            dispositions.of(&row, first_index),
            GenericSignatureDisposition::Refused,
            "a foreign row cannot clear this row"
        );
        assert_eq!(dispositions.dispositions.len(), 2);
        dispositions.record(&row, first_index, GenericSignatureDisposition::Physical);
        assert_eq!(
            dispositions.of(&row, first_index),
            GenericSignatureDisposition::Physical
        );
        assert_eq!(dispositions.dispositions.len(), 1);
        dispositions.record(&row, 9, GenericSignatureDisposition::Physical);
        assert_eq!(dispositions.dispositions.len(), 1);
        assert_eq!(
            dispositions.of(&row, second_index),
            GenericSignatureDisposition::Projected,
            "a vacant row's Physical disposition inserts nothing and leaves other rows alone"
        );
    }

    #[test]
    fn enum_constructor_facts_stay_with_their_own_physical_table_row() {
        let class = owner("rows");
        let (first_row, first_index) = constructor(class.clone(), 3);
        let (second_row, second_index) = constructor(class, 4);
        assert_eq!(
            first_row, second_row,
            "the fixture repeats one raw name and descriptor"
        );
        let mut facts = EnumConstructorSignatures::default();
        facts.record(
            &first_row,
            first_index,
            EnumConstructorSignature::recognized(EnumConstructorSourceTail::Int),
        );
        facts.record(
            &second_row,
            second_index,
            EnumConstructorSignature::recognized(EnumConstructorSourceTail::NoArg),
        );
        assert_eq!(
            facts.of(&first_row, first_index).source_tail(),
            EnumConstructorSourceTail::Int
        );
        assert_eq!(
            facts.of(&second_row, second_index).source_tail(),
            EnumConstructorSourceTail::NoArg
        );
        assert_eq!(
            facts
                .of(&first_row, first_index)
                .refuse_special_erasure()
                .source_tail(),
            EnumConstructorSourceTail::Int
        );
        assert!(
            facts
                .of(&first_row, first_index)
                .refuse_special_erasure()
                .erasure_refused()
        );
        facts.record(&first_row, first_index, EnumConstructorSignature::default());
        assert_eq!(
            facts.of(&first_row, first_index),
            EnumConstructorSignature::default()
        );
        assert_eq!(
            facts.of(&second_row, second_index).source_tail(),
            EnumConstructorSourceTail::NoArg,
            "clearing one row leaves the other row alone"
        );

        let (foreign_row, _) = constructor(owner("another-class"), 4);
        facts.record(
            &foreign_row,
            second_index,
            EnumConstructorSignature::recognized(EnumConstructorSourceTail::Int),
        );
        assert_eq!(
            facts.of(&second_row, second_index).source_tail(),
            EnumConstructorSourceTail::NoArg,
            "another owner's row cannot overwrite this class's row at the same index"
        );
        facts.record(
            &foreign_row,
            second_index,
            EnumConstructorSignature::default(),
        );
        assert_eq!(
            facts.of(&second_row, second_index).source_tail(),
            EnumConstructorSourceTail::NoArg,
            "another owner's absent fact cannot clear this class's row at the same index"
        );
        assert_eq!(
            facts.of(&foreign_row, second_index),
            EnumConstructorSignature::default(),
            "the same index under another owner cannot read this class's row"
        );
    }

    fn candidate(parameters: Vec<(u16, String)>) -> GenericReturnCandidate {
        GenericReturnCandidate {
            observation: crate::observation::Token::candidate(),
            parameters,
            value: crate::report::GenericReturnValue::CompleteBody {
                result_type: None,
                unread_parameter_slots: vec![],
                parameter_read_bcis: vec![],
                parameter_receiver_calls: vec![],
            },
        }
    }

    #[test]
    fn generic_return_candidates_stay_with_their_own_physical_table_row() {
        let class = owner("returns");
        let (first_row, first_index) = constructor(class.clone(), 3);
        let (second_row, second_index) = constructor(class, 4);
        let mut candidates = GenericReturnCandidates::default();
        candidates.record(
            &first_row,
            first_index,
            candidate(vec![(1, "arg1".to_owned())]),
        );
        candidates.record(
            &second_row,
            second_index,
            candidate(vec![(2, "arg2".to_owned())]),
        );
        assert_eq!(
            candidates
                .of(&first_row, first_index)
                .map(|candidate| candidate.parameters.as_slice()),
            Some([(1, "arg1".to_owned())].as_slice()),
            "a repeated raw name and descriptor at another row keeps its own candidate"
        );
        assert_eq!(
            candidates
                .of(&second_row, second_index)
                .map(|candidate| candidate.parameters.as_slice()),
            Some([(2, "arg2".to_owned())].as_slice())
        );
        let (foreign_row, _) = constructor(owner("another-class"), 4);
        assert!(
            candidates.of(&foreign_row, second_index).is_none(),
            "another physical class cannot read this class's row at the same index"
        );
        candidates.record(
            &foreign_row,
            second_index,
            candidate(vec![(3, "arg3".to_owned())]),
        );
        assert_eq!(
            candidates
                .of(&second_row, second_index)
                .map(|candidate| candidate.parameters.as_slice()),
            Some([(2, "arg2".to_owned())].as_slice()),
            "another physical class's row cannot overwrite this class's row"
        );
    }

    fn body_proof(row: &PhysicalMethodId, formal: &str) -> SameClassGenericMethodBodyProof {
        SameClassGenericMethodBodyProof {
            method: row.clone(),
            formal_names: vec![(1, formal.to_owned())],
            return_sources: vec![
                crate::generic_source_proof::SameClassGenericBodyReturnSource::Parameter {
                    slot: 1,
                },
            ],
            condition_slots: Vec::new(),
            throw_sites: Vec::new(),
            field_write_sites: Vec::new(),
            constructor_call_bci: None,
            constructor_init: None,
        }
    }

    #[test]
    fn generic_method_body_proofs_stay_with_their_own_physical_table_row() {
        let class = owner("body-proofs");
        let (row, index) = constructor(class, 3);
        let (foreign_row, foreign_index) = constructor(owner("another-class"), 3);
        let mut proofs = GenericMethodBodyProofs::default();
        proofs.record(&row, index, Some(body_proof(&row, "arg1")));
        proofs.record(&row, index, Some(body_proof(&row, "replaced")));
        assert_eq!(
            proofs
                .of(&row, index)
                .map(|proof| proof.formal_names.as_slice()),
            Some([(1, "replaced".to_owned())].as_slice()),
            "a committed replacement overwrites this row's own proof"
        );
        assert!(
            proofs.of(&foreign_row, foreign_index).is_none(),
            "another owner's row cannot read this class's proof at the same index"
        );
        proofs.record(&foreign_row, foreign_index, None);
        proofs.record(
            &foreign_row,
            foreign_index,
            Some(body_proof(&foreign_row, "arg1")),
        );
        assert!(
            proofs.of(&row, index).is_some(),
            "another owner's row can neither clear nor overwrite this class's row"
        );
        assert!(
            proofs.of(&foreign_row, foreign_index).is_none(),
            "another owner's proof is never this class's row"
        );
        proofs.record(&row, index, Some(body_proof(&foreign_row, "stray")));
        assert_eq!(
            proofs
                .of(&row, index)
                .map(|proof| proof.formal_names.as_slice()),
            Some([(1, "replaced".to_owned())].as_slice()),
            "a proof of another physical method cannot bind this row"
        );
        proofs.record(&row, index, None);
        assert!(
            proofs.of(&row, index).is_none(),
            "clearing this row's own proof leaves the row absent"
        );
    }
}

#[cfg(test)]
#[path = "tests/reference_overload_tests.rs"]
mod reference_overload_tests;

#[cfg(test)]
#[path = "tests/snapshot_hierarchy_tests.rs"]
mod snapshot_hierarchy_tests;
