//! The recovery entry point and the report it produces (P3 1.3's public seam).
//!
//! # One run, one request, one artifact
//!
//! [`recover`] takes the P2 payload by reference ([`MethodIr`], the 1.1 handoff) plus the facts the
//! layer below read ([`RecoveryFacts`]), and produces at most one artifact: the Java text, its
//! segment table, a diagnostic list, the six planes that describe what was produced, and
//! [`RecoveryContent`] — what the artifact holds.
//!
//! # The six planes are written, not inferred from each other
//!
//! Each plane has exactly one input, and no plane is derived from another's value (P3 1.2's
//! independent-input table):
//!
//! | plane | this slice writes it from |
//! | --- | --- |
//! | [`Representation`] | whether any region kept bytecode: all Java → `Java`, any fallback → `Mixed` |
//! | [`Quality`] | how strong the recovered structure is: every region structured → `Structured`, any fallback → `Fallback` |
//! | [`SyntaxStatus`] | whether an alias replaced a spelling the source had: any alias → `NotJava`, else `Unchecked` (nothing in this slice runs a syntax check, so `Checked` is never claimed) |
//! | [`CompileStatus`] | `NotAttempted` — only 3.3's controlled recompilation writes anything else |
//! | [`SemanticValidation`] | `Unproven` — this run checks no invariant of its own, and the P2 run's `LocalInvariants` is that run's evidence, not this one's |
//! | [`VerificationStatus`] | `NotPerformed` — nothing verified the artifact |
//!
//! The combinations the P3 spec states are therefore all reachable without any plane being bent to
//! fit another: `Mixed`/`Fallback` for a body with an unprovable region, and `Java`/`NotJava` for a
//! body whose local is named `int` in the source and `int_` in the text.
//!
//! # The content classification is read from the committed artifact
//!
//! [`RecoveryContent`] is not a second quality: it is read from the emission that committed the
//! artifact — how many statements the emitter wrote that were not fallbacks — and no plane is read
//! from it or writes it. It exists because use `Produced` says only that an artifact was delivered: a
//! report whose whole artifact is reasons and quoted bytecode is `Produced` too, and before this
//! field a caller had to strip comments from [`RecoveryReport::text`] to guess which of the two it
//! held. A stopped run holds no artifact, so the report of a stop states `NotProduced` without asking
//! whether anything was built or written before the refusal.
//!
//! # A stop is not a produced artifact
//!
//! When the budget refuses, the run is cancelled, or a table the payload needs is missing, the
//! report carries no text, no segments, an [`ExecutionReport`] that says so, and a
//! [`RecoveryOutcome::Stopped`] reason naming what refused and where. Nothing in a stopped report can
//! be read as "an empty body was recovered successfully" — that is the property the P3 tasks call
//! out, and the one a caller has to be able to rely on without reading diagnostics.

use jarde_jvm::ir::{CompileStatus, Quality, Representation, SemanticValidation, SyntaxStatus};
use jarde_jvm::method_ir::{Definition, MethodIr, Slot, SsaTable};
use jarde_reader::budget::{Budget, BudgetDimension, UsageSnapshot};
use jarde_reader::classfile::{
    AttributeShell, DescriptorKind, ElementValueFacts, MemberHeader, TypePathEntry,
    VerificationStatus, descriptor_facts,
};
use jarde_reader::model::JvmBytes;
use jarde_reader::model::{
    Diagnostic, DiagnosticSeverity, ExecutionReport, PhysicalDefinitionId, PhysicalMethodId,
    TerminationReason,
};
use jarde_reader::view::LoaderId;
use serde::Serialize;

use crate::accessor::AccessorRecord;
use crate::artifact::{ArtifactSubject, RecoveryArtifact};
use crate::ast::{AssignOp, ConstructorTarget, Expr, ExprKind, StmtKind, Type};
use crate::bridge::{self, BridgeRecord};
use crate::build;
use crate::concat::{self, ConcatRecord};
use crate::declaration::{self, DeclarationRecord};
use crate::decode::Operations;
use crate::emit::{
    Emitted, emit_class_initializer_value as emit_initializer_value, emit_for_projection,
    emit_source_map,
};
use crate::enumswitch::{self, ClassSourceEnumSwitchCandidate, EnumSwitchRecord};
use crate::evidence::{
    EvidencePayload, EvidencePhase, EvidenceRefusal, Materialized, Publication, RecoveryEvidence,
    RecoveryEvidenceKind, RecoveryEvidenceRequest, SegmentPublication,
};
use crate::facts::{
    ACC_ANNOTATION, ACC_INTERFACE, ClassMembers, ConstantValue, FieldAccess, Operation,
    RecoveryFacts,
};

const ACC_ENUM: u16 = 0x4000;
use crate::field::{self, FieldRecord};
use crate::init::{self, InitRecord, NewRecord};
use crate::lambda::LambdaRecord;
use crate::names::NameTable;
use crate::normal_flow::NormalFlowView;
use crate::pass::{
    ACCESSOR, BRIDGE, CONCAT, DECLARATION, ENUMSWITCH, FIELD, INIT, LAMBDA, NEW, RuleVersion,
    SourceTarget,
};
use crate::proof_obligation::{ProofObligationDraft, ProofObligationRecord};
use crate::region::{FallbackReason, Recovered, Region};
use crate::reuse;
use crate::source_map::{OriginSet, SourceMap};
use crate::stop::StopReason;

/// One class-level annotation attribute's original shell and its parsed annotation entries.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassAnnotationAttribute {
    pub attribute: AttributeShell,
    pub annotations: Vec<ElementValueFacts>,
}

/// One member's own `Runtime*Annotations` attribute, kept beside the spelling derived from it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemberAnnotationUses {
    pub attributes: Vec<MemberAnnotationAttribute>,
    pub uses: Vec<String>,
    pub refusals: Vec<String>,
}

/// The raw shell and complete annotation values of one field or method declaration attribute.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemberAnnotationAttribute {
    pub attribute: AttributeShell,
    pub annotations: Vec<ElementValueFacts>,
}

/// One method's own `Runtime*ParameterAnnotations` attribute, including its leading `u1` count.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterAnnotationAttribute {
    pub attribute: AttributeShell,
    /// `None` means the shell was retained after its content could not be read.
    pub parameter_count: Option<u8>,
    pub parameters: Vec<Vec<ElementValueFacts>>,
}

/// Parsed and source-spelled parameter annotations, aligned only by descriptor parameter position.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterAnnotationUses {
    pub attributes: Vec<ParameterAnnotationAttribute>,
    /// One list for each descriptor parameter, including positions with no annotation.
    pub uses_by_position: Vec<Vec<String>>,
    pub refusals: Vec<String>,
}

/// One type annotation shell and every entry it physically contains, with the attempted spelling.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TypeAnnotationUses {
    pub attributes: Vec<TypeAnnotationAttribute>,
    pub field_uses: Vec<String>,
    pub return_uses: Vec<String>,
    /// Descriptor parameter position to type-only source spellings.
    pub parameter_uses: Vec<Vec<String>>,
    /// Refusals retain the entry's owner, target and path in their text.
    pub refusals: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TypeAnnotationAttribute {
    pub attribute: AttributeShell,
    pub annotations: Vec<TypeAnnotationUse>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TypeAnnotationUse {
    pub target_type: u8,
    pub target_info: Vec<u8>,
    pub type_path: Vec<TypePathEntry>,
    pub annotation: ElementValueFacts,
    pub spelling: Option<String>,
    pub refusal: Option<String>,
}

/// Why the facade's arena convergence did not hand this run any declared source type. The
/// arena answers `Missing`, `Ambiguous` or `Unknown` as three distinct non-`Found` facts; the
/// facade folds all three into a `None` request field, and this cause is the only place the
/// distinction survives into the presentation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeclaredTypesCause {
    /// A class the declared facts name is cleanly absent from the environment.
    Missing,
    /// The same declared fact resolved to more than one definition.
    Ambiguous,
    /// The declared fact's shape is outside what this finite domain can bind.
    Unknown,
}

impl DeclaredTypesCause {
    /// The marker spelling the artifact's own comment line carries, so a reader tells the three
    /// refusals apart without any structured report field.
    pub(crate) fn marker_text(self) -> &'static str {
        match self {
            Self::Missing => "Missing",
            Self::Ambiguous => "Ambiguous",
            Self::Unknown => "Unknown",
        }
    }
}

/// Caller-supplied inputs for one method presentation.
///
/// This public structure does not authenticate facts, subject labels or source-edit claims.
/// Public Java entries return `CallerSupplied` reports without a trusted artifact binding;
/// the Engine supplies and checks its own handoff in private read orchestration. The
/// environment-verified entry is [`VerifiedRecoveryRequest`], which checks this request against
/// the analysis whose payload it presents before it may recover anything.
#[derive(Clone, Debug)]
pub struct CallerPreviewRequest<'a> {
    /// The IR payload of the method-analysis run whose body is being presented.
    pub ir: &'a MethodIr,
    /// The two facts the payload does not carry: the method's identity and its debug names. The
    /// decoded operations are not here — they travel inside the payload, so that the branch a
    /// comparison performs, the slot a load names and the value a constant pushes have exactly one
    /// source, the run that decoded them.
    pub facts: &'a RecoveryFacts,
    /// The output language whose syntax the recovery rules may emit. This is a presentation
    /// preference; it does not select physical inputs or platform APIs.
    pub source_target: SourceTarget,
    /// Runtime API selection, independent of the output language.
    pub runtime_profile: jarde_reader::view::RuntimeProfile,
    /// The class's **other members**, as the caller read them beside this body: the declaration and
    /// the decoded body of a member the payload cannot hold, because the payload is one method's
    /// (P3 2.2). A caller that did not read the class's members states `None`, and the accessor rule
    /// then records the table it is missing rather than guessing from a call's name.
    pub members: Option<&'a ClassMembers>,
    /// Member target claims. Allocation, outer value and effect order are checked at each site.
    pub member_inner_targets: &'a [MemberInnerTargetInput],
    /// Static member source-path claim.
    pub(crate) static_member_target: Option<&'a StaticMemberTargetInput>,
    /// Direct functional return target claim for a class projection.
    pub(crate) typed_functional_target: Option<FunctionalTargetInput>,
    /// Claimed interface-special source qualifiers and default targets.
    pub interface_super_calls: &'a [InterfaceSuperCallInput],
    /// Claimed invocation-site source widening and overload targets.
    pub(crate) reference_overload_calls: &'a [ReferenceOverloadCallInput],
    /// Claimed invocation/store source widenings from a snapshot hierarchy.
    pub reference_relations: &'a [ReferenceRelationInput],
    /// Source-type assertions bound to this SSA; the final declaration plan still checks all uses.
    pub(crate) declared_types: Option<&'a DeclaredGenericTypes>,
    /// Why [`Self::declared_types`] is `None`: the facade-level arena convergence answered one
    /// of the three non-`Found` facts and this states which. `None` together with a `None`
    /// [`Self::declared_types`] means this run made no declared-type demand at all.
    pub(crate) declared_types_cause: Option<DeclaredTypesCause>,
    /// Claimed superclass field declarations at exact write sites.
    pub(crate) superclass_field_writes: &'a [SuperclassFieldWriteInput],
    /// Claimed family capture reads at exact child sites.
    pub captured_outer_reads: &'a [CapturedOuterReadInput],
    /// Claimed outer-super bridge calls at exact child sites.
    pub(crate) outer_super_calls: &'a [OuterSuperCallInput],
    /// Proved Java `record` component metadata for Java 21 `SwitchBootstraps.typeSwitch` recovery.
    pub record_pattern_targets: &'a [RecordPatternTargetInput],
    /// Proved `sealed` selector permitted-subtype metadata for Java 21 switch exhaustiveness.
    pub sealed_selectors: &'a [SealedSelectorInput],
    /// Proved direct-superclass `<init>` call contracts for `C.<init>` when declared types are absent.
    pub(crate) direct_super_init_calls: &'a [DirectSuperInitCallInput],
    /// Whether this run's presentation keeps every member class in the pool's own `$` spelling —
    /// no fold projection will rewrite nested names to source nesting in the text this run's
    /// artifacts are placed into. Under that presentation a pool-spelled class literal is a
    /// top-level class in the compiled text, so the structural-reflection reads of
    /// `java/lang/Class` (`getSimpleName`, `getEnclosingClass` and kin) would answer from nesting
    /// metadata the text does not state; the build refuses such a call rather than publishing a
    /// compilable text that behaves differently. A presentation that folds members — which spells
    /// a folded member's own name the source way — states `false`, the default.
    pub pool_spelled_members: bool,
    /// Which **optional evidence** this request wants delivered (change
    /// `add-demand-driven-core-results`, D1): the categories of detail records, and the driver BCI
    /// range they are restricted to. [`RecoveryEvidenceRequest::essential`] — the default
    /// [`RecoveryRequest::new`] states — selects none of them, and the run then delivers the
    /// necessary results: the artifact, the planes, the core gaps and the stops. The selection never
    /// decides whether a rule runs, whether a value is proven or whether a region is refused.
    pub evidence: RecoveryEvidenceRequest,
    /// Caller-supplied subject metadata. It is not a proof that this entry read the named
    /// definition or established the supplied environment. Public Java recovery keeps its result
    /// caller-supplied and unbound even when this label is present. The Engine owns trusted
    /// binding construction beside its immutable analysis and private dependency proofs.
    pub subject: Option<ArtifactSubject>,
    /// Necessary origins for a selected class projection; independent of optional publication.
    pub projection_types: &'a [&'a [u8]],
}

/// The repository's own name for [`CallerPreviewRequest`]: the same caller-supplied preview
/// request under the spelling its existing callers, tests and entries already use. It is a
/// re-export of that one type, not a second request model.
pub use self::CallerPreviewRequest as RecoveryRequest;

/// One declared component of a proved Java `record` target in a Java 21 pattern switch.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RecordPatternComponentInput {
    /// Component name matching the `Record` attribute and accessor method name.
    pub name: JvmBytes,
    /// JVM field descriptor of the component (for example `I` or `Ljava/lang/String;`).
    pub descriptor: JvmBytes,
}

/// Proved Java `record` target metadata supplied to Java 21 `SwitchBootstraps.typeSwitch` recovery.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RecordPatternTargetInput {
    /// Physical definition identity of the record class when resolved from the environment.
    pub definition: Option<PhysicalDefinitionId>,
    /// Record class internal binary name (for example `bench/RecordPattern21$Pair`).
    pub class_name: JvmBytes,
    /// Ordered component list matching the record's `Record` attribute.
    pub components: Vec<RecordPatternComponentInput>,
}

/// Proved closed permitted-subtype set for a Java `sealed` selector in a Java 21 pattern switch.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct SealedSelectorInput {
    /// Physical definition identity of the sealed selector class when resolved from the environment.
    pub definition: Option<PhysicalDefinitionId>,
    /// Sealed selector class internal binary name (for example `bench/Shape`).
    pub selector_class: JvmBytes,
    /// Proved closed list of permitted concrete/subtype internal binary names covering the selector.
    pub permitted_subtypes: Vec<JvmBytes>,
}

#[doc(hidden)]
pub use crate::class_unit::sidecars::{
    AnonymousAllocationCandidate, AnonymousAllocationScan, AnonymousSiteShape,
    ClassEnumConstructorCandidates, ClassEnumConstructorField, ClassEnumConstructorStep,
    ClassEnumConstructorStepKind, ClassInitializerCandidates, ClassInitializerFieldRead,
    ClassInitializerFieldWrite, ClassInitializerStatementKind, ClassInitializerStep,
    ClassSourceAstRetention, ClassSourceCandidates, ClassSourceEnumSwitchFieldUse,
    ClassSourceMethodAst, ClassSourceOptions, ClassSourceRecovery, GenericConstructorCandidate,
    GenericReturnCandidate, IntegerConstantName, IntegerConstantNameUse,
    MemberInnerSourceSegmentInput, MemberInnerTargetInput, ReferenceRelationInput,
};

/// Static member source-path assertion, without a capture-field identity.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct StaticMemberTargetInput {
    pub(crate) definition: PhysicalDefinitionId,
    pub(crate) constructor: PhysicalMethodId,
    pub(crate) owner: JvmBytes,
    pub(crate) outer: JvmBytes,
    pub(crate) simple_name: String,
    pub(crate) constructor_descriptor: JvmBytes,
    pub(crate) source_type_path: Vec<MemberInnerSourceSegmentInput>,
}

/// One proved formal parameter classification for a direct-superclass `super(...)` constructor call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DirectSuperInitParam {
    /// Primitive formal matching physical descriptor `D_j`.
    Primitive(crate::ast::Type),
    /// Concrete zero-type-arg reference formal equal to physical descriptor `D_j`.
    SameAsPhysicalReference,
    /// Concrete zero-type-arg reference formal distinct from physical descriptor `D_j`.
    ExactReference(crate::ast::Type),
    /// Valid reference formal (parameterized, wildcard, etc.) where only bare `null` is admissible.
    NullOnlyReference,
}

impl serde::Serialize for DirectSuperInitParam {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Primitive(ty) => ("Primitive", ty.spell()).serialize(serializer),
            Self::SameAsPhysicalReference => "SameAsPhysicalReference".serialize(serializer),
            Self::ExactReference(ty) => ("ExactReference", ty.spell()).serialize(serializer),
            Self::NullOnlyReference => "NullOnlyReference".serialize(serializer),
        }
    }
}

/// Proved direct-superclass `<init>` call contract for one `super(...)` site in `C.<init>`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct DirectSuperInitCallInput {
    pub(crate) bci: u32,
    pub(crate) descriptor: JvmBytes,
    pub(crate) parameters: Vec<DirectSuperInitParam>,
}

/// Caller assertion about one captured field read in one physical child method.
/// Local matching cannot authenticate the claimed constructor; the Engine establishes it privately.
/// The constructor origin is retained for the family projection; it is never inserted into this
/// method's source map, whose BCIs belong to `method` alone.
#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct CapturedOuterReadInput {
    pub method: PhysicalMethodId,
    pub read_bci: u32,
    pub field_owner: JvmBytes,
    pub field_name: JvmBytes,
    pub field_descriptor: JvmBytes,
    pub outer_internal_name: JvmBytes,
    pub outer_source_name: String,
    pub constructor: PhysicalMethodId,
    pub constructor_write_bci: u32,
}

/// A caller-supplied capture-field replacement with a root method's parameter value.
/// The superclass projection admits the same handoff for a root **local**: the slot is then the
/// local's own, and the presented type is the one the same-run allocation argument carried.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CapturedParameterReadInput {
    pub(crate) method: PhysicalMethodId,
    pub(crate) read_bci: u32,
    pub(crate) field_owner: JvmBytes,
    pub(crate) field_name: JvmBytes,
    pub(crate) field_descriptor: JvmBytes,
    pub(crate) parameter_slot: u16,
    pub(crate) parameter_name: String,
    pub(crate) parameter_presented: Option<Type>,
    pub(crate) constructor: PhysicalMethodId,
    pub(crate) constructor_write_bci: u32,
}

/// Caller assertion about one physical static bridge call. The bridge instruction's
/// BCI belongs to `bridge`, while `call_bci` and `capture_read_bci` belong to `caller`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct OuterSuperCallInput {
    pub(crate) caller: PhysicalMethodId,
    pub(crate) call_bci: u32,
    pub(crate) capture_read_bci: u32,
    pub(crate) argument_bcis: Vec<u32>,
    pub(crate) bridge: PhysicalMethodId,
    pub(crate) bridge_invoke_bci: u32,
    pub(crate) outer_source_name: String,
    pub(crate) target_owner: JvmBytes,
    pub(crate) target_name: JvmBytes,
    pub(crate) target_descriptor: JvmBytes,
}

/// A claim that an exact `invokespecial InterfaceMethodref` can be written as `I.super.m(...)`.
#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct InterfaceSuperCallInput {
    pub owner: JvmBytes,
    pub name: JvmBytes,
    pub descriptor: JvmBytes,
}

/// A caller assertion of an invocation's source upcast and unique overload target.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct ReferenceOverloadCallInput {
    pub(crate) bci: u32,
    pub(crate) source: String,
    pub(crate) target: String,
}

/// Declared source-type facts for one immutable method's SSA. The value vector follows
/// `SsaTable::values_with_ids` order and indexes the interned type nodes. It does not replace
/// physical descriptors, variable identities or the builder's all-write/all-use admission.
/// Like other low-level inputs, caller-supplied facts cannot authenticate an Engine artifact.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub(crate) struct DeclaredGenericTypes {
    pub(crate) declaration: Option<jarde_jvm::resolver::ResolvedMemberRef>,
    pub(crate) class_parameters: Vec<usize>,
    pub(crate) method_parameters: Vec<usize>,
    pub(crate) method_signature: Option<jarde_reader::signature::MethodSignature>,
    pub(crate) receiver: Option<usize>,
    pub(crate) parameters: Vec<(u16, usize)>,
    pub(crate) result: Option<usize>,
    /// This method's physical return descriptor, before Signature substitution.
    pub(crate) erased_result: Option<usize>,
    pub(crate) types: Vec<DeclaredGenericType>,
    /// Declared bounds of class/method variables, with the same scoped node identity.
    pub(crate) bounds: Vec<(usize, Vec<usize>)>,
    /// Nodes whose actual declaration bounds were established; unproved nodes stay available
    /// as facts but cannot authorize a source declaration or an inferred allocation argument.
    pub(crate) admissible: Vec<usize>,
    /// Name lookup in this method's actual source namespace. A type declared in another loader
    /// may have no spellable name here, even when its raw binary name is equal.
    pub(crate) spellings: Vec<(JvmBytes, jarde_jvm::resolver::ResolvedMemberRef)>,
    /// None is unknown; an empty known bound is null-only. Phi inputs are never dropped.
    pub(crate) values: Vec<Option<Vec<usize>>>,
    /// Physical producer/descriptor bounds over that same SSA, before Signature substitution.
    /// A generic source result is not a runtime check or a guarantee about heap contents.
    pub(crate) runtime_values: Vec<Option<Vec<usize>>>,
    /// Positive selected-header upcasts from a runtime bound to a source target's erasure.
    pub(crate) runtime_upcasts: Vec<(usize, usize)>,
    pub(crate) relations: Vec<(usize, usize)>,
    pub(crate) members: Vec<(
        jarde_jvm::method_ir::CanonicalBlockId,
        DeclaredGenericMemberTypes,
    )>,
    /// Calls whose proposed source argument types and casts select the physical declaration.
    /// The builder still checks the rendered arguments and original runtime bounds.
    pub(crate) unique_calls: Vec<DeclaredCallBinding>,
    /// A physical checkcast may retain already-proved arguments at the same selected erasure.
    /// Its original operation is still emitted; this supplies no new runtime cast.
    pub(crate) casts: Vec<(jarde_jvm::method_ir::CanonicalBlockId, u32, usize)>,
    /// This method keeps a refused inherited consumer on a parameterized application whose
    /// erased spelling cannot re-select the physical invoke under the same substituted
    /// hierarchy. The published parameterized class header would not compile beside the
    /// degraded body, so the class head must drop the parameterization for coherence.
    pub(crate) raw_header_fallback: bool,
}

/// A physical call site whose original target is retained in the bound `types.members`
/// declaration. Argument order is invoke source order.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct DeclaredCallBinding {
    pub(crate) block: jarde_jvm::method_ir::CanonicalBlockId,
    pub(crate) bci: u32,
    /// Bound receiver application for source overload lookup. For virtual and interface calls
    /// its selected erasure is the original constant-pool owner.
    pub(crate) lookup_application: usize,
    pub(crate) arguments: Vec<DeclaredCallArgument>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct DeclaredCallArgument {
    pub(crate) source: DeclaredCallArgumentSource,
    /// True means a cast only to the matching bound `Member::Method.parameters[i]`;
    /// never a descriptor guess or a runtime check.
    pub(crate) cast_to_formal: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) enum DeclaredCallArgumentSource {
    Type(usize),
    NullLiteral,
}

/// A source type's identity precedes its spelling. Reference nodes bind to selected definitions;
/// variable nodes identify the declaring class/method and ordinal, so equal names in two scopes
/// or loaders cannot become the same type. Arguments and array components index this same arena.
#[derive(Clone, Debug, Eq, PartialEq, Hash, serde::Serialize)]
pub(crate) enum DeclaredGenericType {
    Base(u8),
    Array(usize),
    Reference {
        declaration: jarde_jvm::resolver::ResolvedMemberRef,
        arguments: Vec<usize>,
    },
    Variable {
        loader: jarde_reader::view::LoaderId,
        owner: jarde_reader::model::PhysicalDefinitionId,
        method: Option<(JvmBytes, JvmBytes)>,
        ordinal: usize,
        name: JvmBytes,
        erasure: JvmBytes,
    },
}

/// An original resolved member and its type under the receiver's declared class arguments.
/// The physical member and BCI stay attached when Java formal/result types differ from erasure.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) enum DeclaredGenericMemberTypes {
    Field {
        bci: u32,
        declaration: jarde_jvm::resolver::ResolvedMemberRef,
        access_flags: u16,
        application: usize,
        ty: usize,
        erased_ty: usize,
    },
    Method {
        bci: u32,
        declaration: jarde_jvm::resolver::ResolvedMemberRef,
        application: usize,
        parameters: Vec<usize>,
        erased_parameters: Vec<usize>,
        result: Option<usize>,
        erased_result: Option<usize>,
        throws: Vec<usize>,
    },
}

/// A type relation belongs to this operation's selected environment. A platform contract is
/// distinct from a physically read header; unresolved facts never authorize an upcast.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReferenceRelation {
    SelectedHeaders,
    PlatformContract { java_release: u16 },
    Incompatible,
    Missing,
    Ambiguous,
    Unknown,
}

impl ReferenceRelation {
    pub(crate) fn is_assignable(self, java_release: u16) -> bool {
        match self {
            Self::SelectedHeaders => true,
            Self::PlatformContract {
                java_release: proved,
            } => proved == java_release,
            Self::Incompatible | Self::Missing | Self::Ambiguous | Self::Unknown => false,
        }
    }
}

/// A selected parent declaration and one exact field instruction. The field plan still checks the
/// receiver's SSA type at this BCI before claiming the write.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct SuperclassFieldWriteInput {
    pub(crate) bci: u32,
    pub(crate) source: JvmBytes,
    pub(crate) owner: JvmBytes,
    pub(crate) name: JvmBytes,
    pub(crate) descriptor: JvmBytes,
}

/// A class consumer owns its request and the candidates that request can produce. Method-only
/// recovery has no collector, so it cannot accidentally collect class-source sidecars.
struct ClassSourceCollector {
    options: ClassSourceOptions,
    candidates: ClassSourceCandidates,
}

impl ClassSourceCollector {
    fn initializer(
        &mut self,
        request: &RecoveryRequest<'_>,
    ) -> Option<&mut Option<ClassInitializerCandidates>> {
        let method = request.facts.method();
        let applicable = method.raw_name().0 == b"<clinit>"
            && method.raw_descriptor().0 == b"()V"
            && method.declaring_class().is_some_and(|class| {
                let flags = class.access_flags();
                (flags & ACC_INTERFACE != 0 && flags & ACC_ANNOTATION == 0)
                    || flags & ACC_ENUM != 0
                    || flags & (ACC_INTERFACE | ACC_ANNOTATION | ACC_ENUM | 0x8000) == 0
            });
        applicable.then_some(&mut self.candidates.initializer)
    }

    fn enum_constructor(
        &mut self,
        request: &RecoveryRequest<'_>,
    ) -> Option<&mut Option<ClassEnumConstructorCandidates>> {
        let method = request.facts.method();
        let applicable = self.options.collect_enum_constructor_candidates
            && method
                .declaring_class()
                .is_some_and(|class| class.access_flags() & ACC_ENUM != 0)
            && method.raw_name().0 == b"<init>"
            && matches!(
                method.raw_descriptor().0.as_slice(),
                b"(Ljava/lang/String;I)V" | b"(Ljava/lang/String;II)V"
            );
        applicable.then_some(&mut self.candidates.enum_constructor)
    }
}

/// One actual emitted receiver, bound to a physical own-field write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceFieldReceiverSite {
    pub(crate) method: jarde_reader::model::PhysicalMethodId,
    pub(crate) bci: u32,
    pub(crate) owner: Vec<u8>,
    pub(crate) name: Vec<u8>,
    pub(crate) descriptor: Vec<u8>,
    pub(crate) source: ClassSourceFieldReceiverSource,
}

/// The source-level form that selected an own instance field at one emitted write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ClassSourceFieldReceiverSource {
    This,
    Parameter { slot: u16 },
    RawLocal { name: String },
}

/// A presented synthetic setter and the physical field write its caller emits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceFieldWriteAccessor {
    pub(crate) callee: jarde_reader::model::PhysicalMethodId,
    pub(crate) owner: Vec<u8>,
    pub(crate) name: Vec<u8>,
    pub(crate) descriptor: Vec<u8>,
}

#[derive(Clone, Copy)]
struct FieldReceiverSitesInput<'a> {
    program: &'a build::Program,
    fields: &'a field::Plan,
    presented: &'a std::collections::BTreeSet<u32>,
    request: &'a RecoveryRequest<'a>,
    names: &'a NameTable,
    reuse: &'a crate::reuse::Plan,
    init_record: &'a InitRecord,
    operations: &'a Operations,
    ssa: &'a SsaTable,
}

fn same_class_field_receiver_sites(
    input: FieldReceiverSitesInput<'_>,
    budget: &mut Budget,
) -> Result<
    (
        Vec<ClassSourceFieldReceiverSite>,
        Vec<ClassSourceFieldWriteAccessor>,
    ),
    StopReason,
> {
    let FieldReceiverSitesInput {
        program,
        fields,
        presented,
        request,
        names,
        reuse,
        init_record,
        operations,
        ssa,
    } = input;
    use crate::ast::{ExprKind, Stmt, StmtKind, Type};
    use jarde_jvm::method_ir::{Definition, Slot};

    enum Node<'a> {
        Stmt(&'a Stmt),
        Expr(&'a crate::ast::Expr),
    }

    fn push_expression_children<'a>(expression: &'a crate::ast::Expr, pending: &mut Vec<Node<'a>>) {
        use crate::ast::ExprKind;
        match &expression.kind {
            ExprKind::LocalAssign { value, .. }
            | ExprKind::InstanceOf { value, .. }
            | ExprKind::Cast { value, .. }
            | ExprKind::Not { value }
            | ExprKind::Neg { value } => pending.push(Node::Expr(value)),
            ExprKind::ArrayAssign { target, value, .. } => {
                pending.push(Node::Expr(target));
                pending.push(Node::Expr(value));
            }
            ExprKind::Call { receiver, args, .. } => {
                pending.extend(args.iter().map(Node::Expr));
                pending.extend(receiver.iter().map(|value| Node::Expr(value)));
            }
            ExprKind::New {
                qualifier, args, ..
            } => {
                pending.extend(args.iter().map(Node::Expr));
                pending.extend(qualifier.iter().map(|value| Node::Expr(value)));
            }
            ExprKind::Lambda {
                body: crate::ast::LambdaBody::Expression(body),
                ..
            } => pending.push(Node::Expr(body)),
            ExprKind::Lambda {
                body: crate::ast::LambdaBody::Block(stmts),
                ..
            } => pending.extend(stmts.iter().map(Node::Stmt)),
            ExprKind::MethodReference { qualifier, .. } => {
                pending.push(Node::Expr(qualifier));
            }
            ExprKind::Field { receiver, .. } => pending.push(Node::Expr(receiver)),
            ExprKind::ArrayLength { array } => pending.push(Node::Expr(array)),
            ExprKind::Index { array, index } => {
                pending.push(Node::Expr(index));
                pending.push(Node::Expr(array));
            }
            ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
                pending.push(Node::Expr(target))
            }
            ExprKind::NewArray {
                lengths,
                initializers,
                ..
            } => {
                pending.extend(initializers.iter().flatten().map(Node::Expr));
                pending.extend(lengths.iter().map(Node::Expr));
            }
            ExprKind::Binary { left, right, .. } => {
                pending.push(Node::Expr(right));
                pending.push(Node::Expr(left));
            }
            ExprKind::Conditional {
                test,
                when_true,
                when_false,
            } => {
                pending.push(Node::Expr(when_false));
                pending.push(Node::Expr(when_true));
                pending.push(Node::Expr(test));
            }
            ExprKind::IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                pending.push(Node::Expr(default));
                for arm in arms.iter().rev() {
                    pending.push(Node::Expr(&arm.value));
                }
                pending.push(Node::Expr(selector));
            }
            ExprKind::TypeSwitch {
                selector,
                arms,
                default,
            } => {
                if let Some(default) = default {
                    pending.push(Node::Expr(default));
                }
                pending.extend(
                    arms.iter()
                        .flat_map(|arm| arm.expressions())
                        .rev()
                        .map(Node::Expr),
                );
                pending.push(Node::Expr(selector));
            }
            ExprKind::Concat { parts } => {
                pending.extend(parts.iter().rev().map(|part| Node::Expr(&part.value)));
            }
            ExprKind::Local(_)
            | ExprKind::Integer(_)
            | ExprKind::IntegerConstantName { .. }
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_)
            | ExprKind::Str(_)
            | ExprKind::Null
            | ExprKind::ClassLiteral { .. }
            | ExprKind::Path(_)
            | ExprKind::QualifiedThis { .. }
            | ExprKind::Super { .. } => {}
        }
    }

    fn build_ssa_instruction_index<'a>(
        ssa: &'a SsaTable,
        budget: &mut Budget,
    ) -> Result<
        std::collections::HashMap<u32, Option<&'a jarde_jvm::method_ir::SsaInstruction>>,
        StopReason,
    > {
        let mut by_bci = std::collections::HashMap::new();
        for block in ssa.blocks() {
            for instruction in block.instructions() {
                let bci = instruction.bci();
                crate::stop::poll(budget, Some(bci))?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(bci),
                )?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(bci),
                )?;
                if by_bci.insert(bci, Some(instruction)).is_some() {
                    by_bci.insert(bci, None);
                }
            }
        }
        Ok(by_bci)
    }

    fn receiver_load_slot(
        bci: u32,
        receiver: jarde_jvm::method_ir::ValueId,
        ssa: &SsaTable,
        instructions: &std::collections::HashMap<
            u32,
            Option<&jarde_jvm::method_ir::SsaInstruction>,
        >,
        budget: &mut Budget,
    ) -> Result<Option<(u16, u32, jarde_jvm::method_ir::ValueId)>, StopReason> {
        crate::stop::poll(budget, Some(bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        let value = ssa.value(receiver);
        if value.uses().len() != 1 || value.uses()[0].bci() != Some(bci) {
            return Ok(None);
        }
        let Some(Some(use_instruction)) = instructions.get(&bci) else {
            return Ok(None);
        };
        if use_instruction
            .reads()
            .iter()
            .filter(|(slot, value)| matches!(slot, Slot::Stack(_)) && *value == receiver)
            .count()
            != 1
        {
            return Ok(None);
        }
        let Definition::Instruction { bci: load_bci, .. } = value.def() else {
            return Ok(None);
        };
        let Some(Some(load)) = instructions.get(load_bci) else {
            return Ok(None);
        };
        if !matches!(load.opcode(), 0x19 | 0x2a..=0x2d) {
            return Ok(None);
        }
        if load
            .writes()
            .iter()
            .filter(|(slot, value)| matches!(slot, Slot::Stack(_)) && *value == receiver)
            .count()
            != 1
        {
            return Ok(None);
        }
        let mut local_reads = load.reads().iter().filter_map(|(slot, value)| match slot {
            Slot::Local(slot) => Some((*slot, *value)),
            Slot::Stack(_) => None,
        });
        let Some((slot, entry)) = local_reads.next() else {
            return Ok(None);
        };
        if local_reads.next().is_some() {
            return Ok(None);
        }
        Ok(Some((slot, *load_bci, entry)))
    }

    #[derive(Clone, Copy)]
    struct InitializedThisContext<'a> {
        init: &'a InitRecord,
        operations: &'a Operations,
        member: &'a PhysicalMethodId,
        class_internal: &'a [u8],
        ssa: &'a SsaTable,
        instructions:
            &'a std::collections::HashMap<u32, Option<&'a jarde_jvm::method_ir::SsaInstruction>>,
    }

    fn initialized_this_value(
        ctx: InitializedThisContext<'_>,
        slot: u16,
        local_value: jarde_jvm::method_ir::ValueId,
        budget: &mut Budget,
    ) -> Result<bool, StopReason> {
        let InitializedThisContext {
            init,
            operations,
            member,
            class_internal,
            ssa,
            instructions,
        } = ctx;
        let Some(init_bci) = init.bci else {
            return Ok(false);
        };
        crate::stop::poll(budget, Some(init_bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(init_bci),
        )?;
        if member.name.0.as_slice() != b"<init>"
            || member.descriptor.0.is_empty()
            || init.target != Some(crate::ast::ConstructorTarget::Super)
            || init.class.as_deref() != Some("java/lang/Object")
            || !init.declares_raw_class(class_internal)
            || !init.presented
            || slot != 0
        {
            return Ok(false);
        }
        let Some(Operation::Invoke(target)) = operations.get(init_bci) else {
            return Ok(false);
        };
        if target.kind() != crate::facts::InvokeKind::Special
            || target.owner() != "java/lang/Object"
            || target.name() != "<init>"
            || target.descriptor() != "()V"
            || target.is_interface_reference()
        {
            return Ok(false);
        }
        let Some(Some(initialize)) = instructions.get(&init_bci) else {
            return Ok(false);
        };
        if initialize.opcode() != 0xb7 {
            return Ok(false);
        }
        let [(Slot::Stack(0), receiver)] = initialize.reads() else {
            return Ok(false);
        };
        let [(Slot::Local(0), initialized)] = initialize.writes() else {
            return Ok(false);
        };
        if *initialized != local_value
            || !matches!(
                ssa.value(local_value).def(),
                Definition::Instruction { bci, .. } if *bci == init_bci
            )
        {
            return Ok(false);
        }
        let Definition::Instruction {
            bci: receiver_load_bci,
            ..
        } = ssa.value(*receiver).def()
        else {
            return Ok(false);
        };
        if *receiver_load_bci >= init_bci {
            return Ok(false);
        }
        let Some(Some(receiver_load)) = instructions.get(receiver_load_bci) else {
            return Ok(false);
        };
        if !matches!(receiver_load.opcode(), 0x19 | 0x2a..=0x2d) {
            return Ok(false);
        }
        let [(Slot::Local(0), entry_this)] = receiver_load.reads() else {
            return Ok(false);
        };
        Ok(matches!(
            ssa.value(*entry_this).def(),
            Definition::Entry {
                slot: Slot::Local(0),
                ..
            }
        ) && receiver_load
            .writes()
            .iter()
            .any(|(write_slot, write_value)| {
                matches!(write_slot, Slot::Stack(_)) && write_value == receiver
            }))
    }

    let Some(declaration) = request.ir.declaration() else {
        return Ok((Vec::new(), Vec::new()));
    };
    let Some(class) = request.facts.method().declaring_class() else {
        return Ok((Vec::new(), Vec::new()));
    };
    let class_internal = class.raw_name().0.as_slice();
    let class_source = class.name().replace('/', ".");
    let method = declaration.identity().clone();
    let Ok(descriptor) = descriptor_facts(
        declaration.descriptor().0.as_slice(),
        DescriptorKind::Method,
    ) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let Some(parameter_slots) = jarde_jvm::method_ir::parameter_positions(
        &descriptor,
        declaration.access_flags() & 0x0008 != 0,
    ) else {
        return Ok((Vec::new(), Vec::new()));
    };

    let mut accessors = Vec::new();
    for site in &program.accessors {
        crate::stop::poll(budget, Some(site.call_site))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(site.call_site),
        )?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(site.call_site),
        )?;
        if !site.presented
            || site.evidence.shape != Some(crate::accessor::AccessorShape::FieldWrite)
        {
            continue;
        }
        let (Some(callee), Some(field)) = (&site.evidence.identity, &site.evidence.field) else {
            continue;
        };
        accessors.push(ClassSourceFieldWriteAccessor {
            callee: callee.clone(),
            owner: field.owner.0.as_slice().to_vec(),
            name: field.name.0.as_slice().to_vec(),
            descriptor: field.descriptor.0.as_slice().to_vec(),
        });
    }

    // Static bodies without formals cannot supply this slice's direct-formal receiver or a
    // raw local initialized from one. Accessor guards above still describe their emitted calls.
    if parameter_slots.is_empty() && declaration.access_flags() & 0x0008 != 0 {
        return Ok((Vec::new(), accessors));
    }

    // Do not walk an unrelated method's full AST. The prior committed-presentation pass already
    // charged this complete AST; this narrow pass is needed only for a committed own instance write.
    let mut has_candidate = false;
    for bci in presented {
        crate::stop::poll(budget, Some(*bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(*bci),
        )?;
        if fields.claim(*bci).is_some_and(|(evidence, shape)| {
            evidence.access == crate::facts::FieldAccess::Write
                && !evidence.is_static
                && evidence.owner.0.as_slice() == class_internal
                && matches!(evidence.descriptor.0.as_slice().first(), Some(b'L' | b'['))
                && shape.writes()
        }) {
            has_candidate = true;
            break;
        }
    }
    if !has_candidate {
        return Ok((Vec::new(), accessors));
    }

    let instructions = build_ssa_instruction_index(ssa, budget)?;
    let mut writes = Vec::<&Stmt>::new();
    let mut write_counts = std::collections::HashMap::<u32, usize>::new();
    let mut declarations = std::collections::HashMap::<
        String,
        Vec<(u32, &Type, Option<&String>, Option<&crate::ast::Expr>)>,
    >::new();
    let mut rebound = std::collections::HashSet::<String>::new();
    let mut pending: Vec<_> = program.stmts.iter().map(Node::Stmt).collect();
    while let Some(node) = pending.pop() {
        let at = match node {
            Node::Stmt(statement) => statement.origin.primary().bci(),
            Node::Expr(expression) => expression.origin.primary().bci(),
        };
        crate::stop::poll(budget, Some(at))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(at),
        )?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(at),
        )?;
        match node {
            Node::Expr(expression) => {
                if let ExprKind::LocalAssign { name, .. } = &expression.kind {
                    rebound.insert(name.clone());
                }
                push_expression_children(expression, &mut pending);
            }
            Node::Stmt(statement) => match &statement.kind {
                StmtKind::Declare {
                    ty,
                    source_type_name,
                    name,
                    value,
                } => {
                    declarations.entry(name.clone()).or_default().push((
                        at,
                        ty,
                        source_type_name.as_ref(),
                        value.as_ref(),
                    ));
                    pending.extend(value.iter().map(Node::Expr));
                }
                StmtKind::Assign { name, value } => {
                    rebound.insert(name.clone());
                    pending.push(Node::Expr(value));
                }
                StmtKind::FieldAssign {
                    receiver, value, ..
                } => {
                    writes.push(statement);
                    *write_counts.entry(at).or_default() += 1;
                    pending.push(Node::Expr(value));
                    pending.extend(receiver.iter().map(Node::Expr));
                }
                StmtKind::Expr(value) | StmtKind::Throw { value } => {
                    pending.push(Node::Expr(value));
                }
                StmtKind::Assert { cond, message } => {
                    pending.extend(message.iter().map(Node::Expr));
                    pending.push(Node::Expr(cond));
                }
                StmtKind::IndexAssign {
                    array,
                    index,
                    value,
                    ..
                } => {
                    pending.push(Node::Expr(value));
                    pending.push(Node::Expr(index));
                    pending.push(Node::Expr(array));
                }
                StmtKind::ConstructorCall { args, .. } => {
                    pending.extend(args.iter().map(Node::Expr));
                }
                StmtKind::Return { value } => pending.extend(value.iter().map(Node::Expr)),
                StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    pending.extend(else_body.iter().map(Node::Stmt));
                    pending.extend(then_body.iter().map(Node::Stmt));
                    pending.push(Node::Expr(cond));
                }
                StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
                    pending.extend(body.iter().map(Node::Stmt));
                    pending.push(Node::Expr(cond));
                }
                StmtKind::For {
                    init,
                    cond,
                    update,
                    body,
                    ..
                } => {
                    pending.extend(body.iter().map(Node::Stmt));
                    pending.push(Node::Stmt(update));
                    pending.push(Node::Expr(cond));
                    pending.push(Node::Stmt(init));
                }
                StmtKind::ForEach {
                    name,
                    iterable,
                    body,
                    ..
                } => {
                    rebound.insert(name.clone());
                    pending.extend(body.iter().map(Node::Stmt));
                    pending.push(Node::Expr(iterable));
                }
                StmtKind::Switch { value, arms } => {
                    for arm in arms.iter().rev() {
                        pending.extend(arm.body.iter().rev().map(Node::Stmt));
                    }
                    pending.push(Node::Expr(value));
                }
                StmtKind::Try {
                    resources,
                    catches,
                    body,
                    finally_body,
                } => {
                    for resource in resources {
                        rebound.insert(resource.name.clone());
                        pending.push(Node::Expr(&resource.value));
                    }
                    for catch in catches.iter().rev() {
                        rebound.insert(catch.name.clone());
                        pending.extend(catch.body.iter().rev().map(Node::Stmt));
                    }
                    pending.extend(body.iter().rev().map(Node::Stmt));
                    if let Some(body) = finally_body {
                        pending.extend(body.iter().rev().map(Node::Stmt));
                    }
                }
                StmtKind::Synchronized { lock, body } => {
                    pending.extend(body.iter().map(Node::Stmt));
                    pending.push(Node::Expr(lock));
                }
            },
        }
    }

    let mut receivers = Vec::new();
    for statement in writes {
        let bci = statement.origin.primary().bci();
        crate::stop::poll(budget, Some(bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        if statement.origin.primary().method().is_some() || !presented.contains(&bci) {
            continue;
        }
        if write_counts.get(&bci) != Some(&1) {
            continue;
        }
        let StmtKind::FieldAssign {
            receiver: Some(receiver),
            name,
            op: crate::ast::AssignOp::Assign,
            ..
        } = &statement.kind
        else {
            continue;
        };
        let ExprKind::Local(local_name) = &receiver.kind else {
            continue;
        };
        if receiver.origin.primary().method().is_some() {
            continue;
        }
        let Some((evidence, shape)) = fields.claim(bci) else {
            continue;
        };
        if evidence.access != crate::facts::FieldAccess::Write
            || evidence.is_static
            || evidence.owner.0.as_slice() != class_internal
            || evidence.name != JvmBytes::from_unicode(name)
            || !matches!(evidence.descriptor.0.as_slice().first(), Some(b'L' | b'['))
            || !shape.writes()
        {
            continue;
        }
        let Some(receiver_value) = shape.receiver else {
            continue;
        };
        let Some((slot, load_bci, local_value)) =
            receiver_load_slot(bci, receiver_value, ssa, &instructions, budget)?
        else {
            continue;
        };
        if receiver.origin.primary().bci() != load_bci {
            continue;
        }
        let local_definition = ssa.value(local_value).def();

        let is_this_source =
            if local_name == "this" && declaration.access_flags() & 0x0008 == 0 && slot == 0 {
                matches!(
                    local_definition,
                    Definition::Entry {
                        slot: Slot::Local(0),
                        ..
                    }
                ) || initialized_this_value(
                    InitializedThisContext {
                        init: init_record,
                        operations,
                        member: &method,
                        class_internal,
                        ssa,
                        instructions: &instructions,
                    },
                    slot,
                    local_value,
                    budget,
                )?
            } else {
                false
            };
        let source = if is_this_source {
            Some(ClassSourceFieldReceiverSource::This)
        } else {
            crate::stop::poll(budget, Some(bci))?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                u64::try_from(parameter_slots.len()).unwrap_or(u64::MAX),
                Some(bci),
            )?;
            let matching_parameter_slots: Vec<_> = parameter_slots
                .iter()
                .copied()
                .filter(|parameter_slot| {
                    names
                        .whole(*parameter_slot)
                        .is_some_and(|parameter| parameter.text() == local_name)
                })
                .collect();
            if matching_parameter_slots.len() == 1
                && matching_parameter_slots.first() == Some(&slot)
                && !declarations.contains_key(local_name)
                && !rebound.contains(local_name)
                && reuse.variable_at(slot, load_bci)
                    == Some(crate::names::LocalVariable::whole(slot))
                && matches!(local_definition, Definition::Entry { slot: Slot::Local(entry_slot), .. } if entry_slot == &slot)
            {
                Some(ClassSourceFieldReceiverSource::Parameter { slot })
            } else if matching_parameter_slots.is_empty()
                && !rebound.contains(local_name)
                && receiver.presented.as_ref().is_some_and(|ty| {
                    matches!(ty, Type::Reference(source_name) if source_name == &class_source)
                })
                && declarations.get(local_name).is_some_and(|decls| {
                    decls.len() == 1
                        && matches!(local_definition, Definition::Instruction { bci: store_bci, .. } if *store_bci == decls[0].0)
                        && *decls[0].1 == Type::Reference(class_source.clone())
                        && decls[0]
                            .2
                            .map(|name| name.as_str())
                            .is_none_or(|source_name| source_name == class_source)
                })
                && declarations.get(local_name).is_some_and(|decls| {
                    let Some((_, _, _, Some(initializer))) = decls.first() else {
                        return false;
                    };
                    let ExprKind::Local(parameter_name) = &initializer.kind else {
                        return false;
                    };
                    let Some((store_bci, _, _, _)) = decls.first() else {
                        return false;
                    };
                    let Definition::Instruction { bci: actual_store, .. } = local_definition else {
                        return false;
                    };
                    if actual_store != store_bci {
                        return false;
                    }
                    let Some(Some(store)) = instructions.get(actual_store) else {
                        return false;
                    };
                    let local_write_count = store
                        .writes()
                        .iter()
                        .filter(|(store_slot, value)| {
                            *store_slot == Slot::Local(slot) && *value == local_value
                        })
                        .count();
                    let stack_values: Vec<_> = store
                        .reads()
                        .iter()
                        .filter_map(|(store_slot, value)| {
                            matches!(store_slot, Slot::Stack(_)).then_some(*value)
                        })
                        .collect();
                    if local_write_count != 1 || stack_values.len() != 1 {
                        return false;
                    }
                    if initializer.origin.primary().method().is_some() {
                        return false;
                    }
                    let initializer_bci = initializer.origin.primary().bci();
                    let Definition::Instruction {
                        bci: initializer_load_bci,
                        ..
                    } = ssa.value(stack_values[0]).def()
                    else {
                        return false;
                    };
                    if *initializer_load_bci != initializer_bci
                        || ssa.value(stack_values[0]).uses().len() != 1
                        || ssa.value(stack_values[0]).uses()[0].bci() != Some(*actual_store)
                    {
                        return false;
                    }
                    let Some(Some(initializer_load)) = instructions.get(&initializer_bci) else {
                        return false;
                    };
                    if !matches!(initializer_load.opcode(), 0x19 | 0x2a..=0x2d)
                        || initializer_load
                            .writes()
                            .iter()
                            .filter(|(load_slot, value)| {
                                matches!(load_slot, Slot::Stack(_)) && *value == stack_values[0]
                            })
                            .count()
                            != 1
                    {
                        return false;
                    }
                    let mut initializer_local_reads = initializer_load
                        .reads()
                        .iter()
                        .filter_map(|(load_slot, value)| match load_slot {
                            Slot::Local(load_slot) => Some((*load_slot, *value)),
                            Slot::Stack(_) => None,
                        });
                    let Some((parameter_slot, parameter_value)) = initializer_local_reads.next()
                    else {
                        return false;
                    };
                    if initializer_local_reads.next().is_some()
                        || !parameter_slots.contains(&parameter_slot)
                        || reuse.variable_at(parameter_slot, initializer_bci)
                            != Some(crate::names::LocalVariable::whole(parameter_slot))
                    {
                        return false;
                    }
                    let Definition::Entry {
                        slot: Slot::Local(entry_parameter_slot),
                        ..
                    } = ssa.value(parameter_value).def()
                    else {
                        return false;
                    };
                    *entry_parameter_slot == parameter_slot
                        && names
                            .whole(parameter_slot)
                            .is_some_and(|parameter| parameter.text() == parameter_name)
                        && reuse.variable_at(slot, *actual_store)
                            == Some(crate::names::LocalVariable::whole(slot))
                        && reuse.variable_at(slot, load_bci)
                            == Some(crate::names::LocalVariable::whole(slot))
                        && !declarations.contains_key(parameter_name)
                        && !rebound.contains(parameter_name)
                })
            {
                Some(ClassSourceFieldReceiverSource::RawLocal {
                    name: local_name.clone(),
                })
            } else {
                None
            }
        };
        let Some(source) = source else {
            continue;
        };
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(bci),
        )?;
        receivers.push(ClassSourceFieldReceiverSite {
            method: method.clone(),
            bci,
            owner: evidence.owner.0.as_slice().to_vec(),
            name: evidence.name.0.as_slice().to_vec(),
            descriptor: evidence.descriptor.0.as_slice().to_vec(),
            source,
        });
    }

    Ok((receivers, accessors))
}

/// The exact invocation identity used to join retained AST nodes with this run's physical call
/// census. The caller is the AST's own [`PhysicalMethodId`], so a BCI is never used without its
/// method and class-file definition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeKey {
    pub(crate) call_bci: u32,
    pub(crate) opcode: u8,
    pub(crate) target: crate::facts::CallTarget,
}

/// One physical anchor from a retained AST expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstAnchor {
    pub bci: u32,
    pub method: Option<PhysicalMethodId>,
    pub provenance: crate::source_map::Provenance,
}

/// The small amount of AST information needed to join an expression with its physical value.
/// This is a site descriptor, not a second AST or a source-type proof.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeAstExpression {
    pub primary: ClassSourceAstAnchor,
    pub derived: Vec<ClassSourceAstAnchor>,
    pub direct_local_name: Option<String>,
    /// True only for the literal `null` AST node; this does not infer a reference type.
    pub null_literal: bool,
    pub shape: ClassSourceAstExpressionShape,
    /// The type the existing AST emitter presents for this expression. This is auxiliary matching
    /// evidence only; generic source types must come from a committed declaration and its source
    /// consumers must be proved separately.
    pub presented_type: Option<crate::ast::Type>,
    /// A narrowly recognized descriptor-reference wrapper added by invocation argument
    /// presentation for a target-typed call or `null` literal. Physical checkcasts never populate
    /// this field.
    pub presentation_wrapper: Option<ClassSourceAstPresentationWrapper>,
}

/// The source-only argument wrapper produced for an invocation's erased reference parameter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstPresentationWrapper {
    pub ty: crate::ast::Type,
    pub child: Box<ClassSourceInvokeAstExpression>,
}

/// One requested invocation that has a unique matching node in a complete retained method AST.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeAstSite {
    pub caller: PhysicalMethodId,
    pub key: ClassSourceInvokeKey,
    pub ast_name: String,
    pub receiver: Option<ClassSourceInvokeAstExpression>,
    pub arguments: Vec<ClassSourceInvokeAstExpression>,
}

/// An AST field write target supplied by the same-run physical field census.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeFieldTarget {
    pub write_bci: u32,
    pub owner: JvmBytes,
    pub name: JvmBytes,
    pub descriptor: JvmBytes,
}

/// A finite classification of one direct AST use of an invocation result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ClassSourceInvokeResultUseKind {
    DirectReturn {
        consumer_bci: u32,
    },
    DirectCallArgument {
        consumer: Option<ClassSourceInvokeKey>,
        argument_index: usize,
    },
    FieldWrite {
        target: ClassSourceInvokeFieldTarget,
    },
    LocalStore {
        write_bci: u32,
        local_name: String,
    },
    Other {
        consumer_bci: u32,
    },
}

/// One result expression and the direct source position that consumes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeResultUse {
    pub producer: ClassSourceInvokeKey,
    pub kind: ClassSourceInvokeResultUseKind,
    pub expression: ClassSourceInvokeAstExpression,
}

/// One call-argument cast approved by the caller's completed source-type and overload proof.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeArgumentCast {
    pub(crate) call_bci: u32,
    pub(crate) opcode: u8,
    pub(crate) target: crate::facts::CallTarget,
    pub(crate) argument_index: usize,
    pub(crate) ty: crate::ast::Type,
}

/// Exact argument position whose proved `(Object)` source-presentation wrapper may be removed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInvokeArgumentPresentationCast {
    pub(crate) call_bci: u32,
    pub(crate) opcode: u8,
    pub(crate) target: crate::facts::CallTarget,
    pub(crate) argument_index: usize,
}

/// One declaration the retained AST actually emits for a local variable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstLocalDeclaration {
    pub bci: u32,
    pub name: String,
    pub ty: crate::ast::Type,
    pub source_type_name: Option<String>,
    /// Statement anchors of enclosing lexical containers, outermost first.
    pub scope_anchors: Vec<ClassSourceAstAnchor>,
}

/// A retained formal's emitted name tied to its physical JVM local slot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceMethodFormalName {
    pub(crate) slot: u16,
    pub(crate) name: String,
}

/// The intentionally small set of expression forms a caller can classify without another AST.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ClassSourceAstExpressionShape {
    Local,
    Null,
    New {
        ty: String,
        argument_count: usize,
        qualified: bool,
    },
    Call {
        name: String,
        argument_count: usize,
    },
    BooleanNotLocal {
        local_name: String,
        primary: Box<ClassSourceAstAnchor>,
        derived: Vec<ClassSourceAstAnchor>,
        presented_type: Option<crate::ast::Type>,
    },
    Cast,
    Literal,
    StringLiteral,
    Other,
}

/// One catch scope that can shadow an emitted formal name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstCatchScope {
    pub try_bci: u32,
    pub exception_type: String,
    pub local_name: String,
}

/// One actual expression consumer in a complete supported method body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstBodyConsumer {
    pub bci: u32,
    pub expression: ClassSourceInvokeAstExpression,
    pub catch_scopes: Vec<ClassSourceAstCatchScope>,
}

/// One actual field assignment statement's expressions, with its exact AST field spelling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstFieldWriteConsumer {
    pub bci: u32,
    pub name: String,
    pub op: crate::ast::AssignOp,
    pub receiver: Option<ClassSourceInvokeAstExpression>,
    pub value: ClassSourceInvokeAstExpression,
    pub catch_scopes: Vec<ClassSourceAstCatchScope>,
}

/// One actual constructor invocation statement retained from the constructor body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAstConstructorCallConsumer {
    pub bci: u32,
    pub target: crate::ast::ConstructorTarget,
    pub arguments: Vec<ClassSourceInvokeAstExpression>,
    pub catch_scopes: Vec<ClassSourceAstCatchScope>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceMethodBodyConsumers {
    /// The constructor prologue decided by this same method run, retained independently of the
    /// selected public rule-detail report. `None` means the run had no verified prologue.
    pub(crate) init_record: Option<crate::init::InitRecord>,
    pub(crate) returns: Vec<ClassSourceAstBodyConsumer>,
    pub(crate) conditions: Vec<ClassSourceAstBodyConsumer>,
    pub(crate) throws: Vec<ClassSourceAstBodyConsumer>,
    /// Ordinary invocation expression statements admitted only when their AST call exactly joins
    /// this method's unique same-run invocation target at the expression BCI.
    pub(crate) invocation_statements: Vec<ClassSourceAstBodyConsumer>,
    pub(crate) field_writes: Vec<ClassSourceAstFieldWriteConsumer>,
    pub(crate) constructor_calls: Vec<ClassSourceAstConstructorCallConsumer>,
    pub return_void_bcis: Vec<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAnonymousConstructorInitializer {
    pub(crate) bci: u32,
    pub(crate) super_owner: JvmBytes,
    pub(crate) owner: JvmBytes,
    pub(crate) name: JvmBytes,
    pub(crate) descriptor: JvmBytes,
}

/// The exact anonymous allocation retained from one class-source recovery run, when present, with
/// the statement position that produced it.
#[doc(hidden)]
pub fn class_source_anonymous_return_site(
    ast: &ClassSourceMethodAst,
) -> Option<(Vec<u32>, String, Vec<u32>, AnonymousSiteShape)> {
    let (bcis, ty, args, shape) = class_source_anonymous_site(&ast.projection.program)?;
    Some((
        bcis,
        ty.to_owned(),
        args.iter().map(|arg| arg.origin.primary().bci()).collect(),
        shape,
    ))
}

/// The exact first argument BCI only when the direct-return allocation passes its own receiver as
/// the sole argument. Used to erase an anonymous class's proved synthetic enclosing-instance ctor
/// argument from the source-level interface creation.
pub(crate) fn class_source_anonymous_outer_argument_bci(ast: &ClassSourceMethodAst) -> Option<u32> {
    let bci = class_source_anonymous_single_argument_bci(ast)?;
    let (_, _, args) = class_source_direct_return_new(&ast.projection.program)?;
    let [argument] = args else { return None };
    (matches!(argument.kind, crate::ast::ExprKind::Local(ref name) if name == "this")
        && argument.origin.primary().bci() == bci)
        .then_some(bci)
}

/// The exact BCI of a direct-return site's sole constructor argument, regardless of its source
/// expression. The facade may erase it only after a physical capture proof closes that value.
pub(crate) fn class_source_anonymous_single_argument_bci(
    ast: &ClassSourceMethodAst,
) -> Option<u32> {
    let (_, _, args) = class_source_direct_return_new(&ast.projection.program)?;
    let [argument] = args else { return None };
    Some(argument.origin.primary().bci())
}

/// The same-run source spelling of one site argument: the local name and the presented type when
/// — and only when — the argument is exactly a local reference. The facade may hide the argument
/// and re-spell the proved capture reads as this local only after the role partition and the
/// allocation-site scan have closed the value; any other expression shape returns `None` and keeps
/// the physical presentation. Both site shapes are taken: the only caller is the superclass
/// projection's capture-site proof, which consumes direct-return and local-declaration sites.
pub(crate) fn class_source_anonymous_argument_local(
    ast: &ClassSourceMethodAst,
    index: usize,
) -> Option<(String, Option<Type>)> {
    let (_, _, args, _) = class_source_anonymous_site(&ast.projection.program)?;
    let argument = args.get(index)?;
    let crate::ast::ExprKind::Local(name) = &argument.kind else {
        return None;
    };
    Some((name.clone(), argument.presented.clone()))
}

/// The same-run source spelling of one allocation's argument, read from the allocation node the
/// presentation wrote at `allocation_bci` — **wherever its statement sits**.
///
/// [`class_source_anonymous_argument_local`] reads the same spelling out of the site scan's two
/// statement shapes; the double-brace allocation point owns a third one (the allocation is the
/// value of an assignment — the static initializer's field write), so it reads the node by the
/// emission's own match instead. `None` unless the expression is exactly a local reference.
pub(crate) fn class_source_allocation_argument_local(
    ast: &ClassSourceMethodAst,
    allocation_bci: u32,
    index: usize,
) -> Option<(String, Option<Type>)> {
    let expression = allocation_expression(&ast.projection.program.stmts, allocation_bci)?;
    let ExprKind::New { args, .. } = &expression.kind else {
        return None;
    };
    let argument = args.get(index)?;
    let ExprKind::Local(name) = &argument.kind else {
        return None;
    };
    Some((name.clone(), argument.presented.clone()))
}

/// Whether one allocation's class name is the pool form of an anonymous child of `root`: the
/// root's own internal name, `$`, and an anonymous ordinal.
///
/// The shape is the cheap reading of javac's own minting scheme; the class's `InnerClasses` row
/// (an anonymous row has neither an outer class nor an inner name) is the admission's own proof of
/// the same fact. The double-brace allocation point reads it in both layers: the recovery layer
/// retains this body's AST for it, and the class-source admission selects the site with it.
pub(crate) fn class_source_anonymous_child_name(root: &[u8], child: &[u8]) -> bool {
    child
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix(b"$"))
        .is_some_and(|ordinal| !ordinal.is_empty() && ordinal.iter().all(u8::is_ascii_digit))
}

/// Whether this body's own allocation scan holds a verified allocation of one of the **declaring
/// class's own** anonymous children (`X$N`) — the double-brace allocation point's cheap
/// pre-filter, read before the AST is retained.
fn allocates_an_anonymous_child(
    request: &RecoveryRequest<'_>,
    anonymous_allocations: Option<&Option<AnonymousAllocationScan>>,
) -> bool {
    let Some(declaring) = request
        .facts
        .method()
        .declaring_class()
        .map(|class| class.raw_name())
    else {
        return false;
    };
    anonymous_allocations
        .and_then(|scan| scan.as_ref())
        .is_some_and(|scan| {
            scan.allocations.iter().any(|site| {
                site.verified && class_source_anonymous_child_name(&declaring.0, &site.class.0)
            })
        })
}

/// The `new` expression one presentation wrote at `allocation_bci`: the node the anonymous
/// emission itself matches — the allocation's own type with the BCI on the expression's primary
/// anchor or on one of its derived ones.
fn allocation_expression(statements: &[crate::ast::Stmt], allocation_bci: u32) -> Option<&Expr> {
    let mut statements: Vec<&crate::ast::Stmt> = statements.iter().collect();
    let mut expressions: Vec<&Expr> = Vec::new();
    while let Some(statement) = statements.pop() {
        use StmtKind as K;
        match &statement.kind {
            K::Declare { value, .. } => expressions.extend(value.iter()),
            K::Assign { value, .. } | K::Expr(value) | K::Throw { value } => {
                expressions.push(value)
            }
            K::FieldAssign {
                receiver, value, ..
            } => {
                expressions.extend(receiver.iter());
                expressions.push(value);
            }
            K::IndexAssign {
                array,
                index,
                value,
                ..
            } => expressions.extend([array, index, value]),
            K::ConstructorCall { args, .. } => expressions.extend(args),
            K::Return { value } => expressions.extend(value.iter()),
            K::Assert { cond, message } => {
                expressions.push(cond);
                expressions.extend(message.iter());
            }
            K::If {
                cond,
                then_body,
                else_body,
            } => {
                expressions.push(cond);
                statements.extend(then_body);
                statements.extend(else_body);
            }
            K::While { cond, body, .. } | K::DoWhile { cond, body, .. } => {
                expressions.push(cond);
                statements.extend(body);
            }
            K::For {
                init,
                cond,
                update,
                body,
                ..
            } => {
                statements.push(init);
                statements.push(update);
                expressions.push(cond);
                statements.extend(body);
            }
            K::ForEach { iterable, body, .. } => {
                expressions.push(iterable);
                statements.extend(body);
            }
            K::Switch { value, arms } => {
                expressions.push(value);
                for arm in arms {
                    statements.extend(&arm.body);
                }
            }
            K::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                for resource in resources {
                    expressions.push(&resource.value);
                }
                for catch in catches {
                    statements.extend(&catch.body);
                }
                statements.extend(body);
                statements.extend(finally_body.iter().flatten());
            }
            K::Synchronized { lock, body } => {
                expressions.push(lock);
                statements.extend(body);
            }
            K::Break { .. } | K::Continue { .. } | K::Fallback { .. } => {}
        }
    }
    while let Some(expression) = expressions.pop() {
        if matches!(&expression.kind, ExprKind::New { .. })
            && (expression.origin.primary().bci() == allocation_bci
                || expression
                    .origin
                    .derived()
                    .iter()
                    .any(|origin| origin.bci() == allocation_bci))
        {
            return Some(expression);
        }
        use ExprKind as E;
        match &expression.kind {
            E::LocalAssign { value, .. } => expressions.push(value),
            E::ArrayAssign { target, value, .. } => {
                expressions.push(target);
                expressions.push(value);
            }
            E::Call { receiver, args, .. } => {
                expressions.extend(receiver.iter().map(|receiver| &**receiver));
                expressions.extend(args);
            }
            E::New {
                qualifier, args, ..
            } => {
                expressions.extend(qualifier.iter().map(|qualifier| &**qualifier));
                expressions.extend(args);
            }
            E::Lambda {
                body: crate::ast::LambdaBody::Expression(body),
                ..
            } => expressions.push(body),
            // A lambda's block is a nested lexical boundary of the text: its statements are read
            // like any other statements.
            E::Lambda {
                body: crate::ast::LambdaBody::Block(stmts),
                ..
            } => statements.extend(stmts),
            E::MethodReference { qualifier, .. } => expressions.push(qualifier),
            E::Field { receiver, .. } => expressions.push(receiver),
            E::Index { array, index } => expressions.extend([&**array, &**index]),
            E::PostfixUpdate { target, .. } | E::PrefixUpdate { target, .. } => {
                expressions.push(target)
            }
            E::ArrayLength { array } => expressions.push(array),
            E::NewArray {
                lengths,
                initializers,
                ..
            } => {
                expressions.extend(lengths);
                expressions.extend(initializers.iter().flatten());
            }
            E::Binary { left, right, .. } => expressions.extend([&**left, &**right]),
            E::Conditional {
                test,
                when_true,
                when_false,
            } => expressions.extend([&**test, &**when_true, &**when_false]),
            E::IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                expressions.push(selector);
                expressions.extend(arms.iter().map(|arm| &arm.value));
                expressions.push(default);
            }
            E::TypeSwitch {
                selector,
                arms,
                default,
            } => {
                expressions.push(selector);
                expressions.extend(arms.iter().flat_map(|arm| arm.expressions()));
                if let Some(default) = default {
                    expressions.push(default);
                }
            }
            E::Concat { parts } => expressions.extend(parts.iter().map(|part| &part.value)),
            E::Cast { value, .. } => expressions.push(value),
            E::Not { value } | E::Neg { value } => expressions.push(value),
            E::InstanceOf { value, .. } => expressions.push(value),
            E::Local(_)
            | E::Integer(_)
            | E::IntegerConstantName { .. }
            | E::Boolean(_)
            | E::Long(_)
            | E::Float(_)
            | E::Double(_)
            | E::Str(_)
            | E::Null
            | E::ClassLiteral { .. }
            | E::Path(_)
            | E::QualifiedThis { .. }
            | E::Super { .. } => {}
        }
    }
    None
}

/// The same-run spelling for the sole physical parameter at `slot`. This bounded helper is used
/// only after a descriptor/SSA proof has established that the anonymous constructor receives that
/// exact entry parameter.
pub(crate) fn class_source_single_parameter_name(
    ast: &ClassSourceMethodAst,
    slot: u16,
) -> Option<String> {
    (slot == 0 && ast.projection.parameter_names.len() == 1)
        .then(|| ast.projection.parameter_names[0].clone())
        .flatten()
}

/// The first retained instruction BCI of the AST's own complete physical method.
pub(crate) fn class_source_method_first_instruction_bci(ast: &ClassSourceMethodAst) -> Option<u32> {
    if ast.projection.complete_code {
        ast.projection.instruction_bcis.first().copied()
    } else {
        None
    }
}

/// Returns the uniquely retained opcode for one physical instruction BCI.
pub(crate) fn class_source_instruction_opcode(
    ast: &ClassSourceMethodAst,
    bci: u32,
    budget: &mut Budget,
) -> Result<Option<u8>, crate::stop::StopReason> {
    let source = &ast.projection;
    if !source.complete_code
        || source.instruction_bcis.len() != source.instruction_count
        || source.instruction_opcodes.len() != source.instruction_count
    {
        return Ok(None);
    }
    charge_class_source_metadata(budget, source.instruction_count, Some(bci))?;
    let mut found = None;
    for (candidate, opcode) in &source.instruction_opcodes {
        crate::stop::poll(budget, Some(*candidate))?;
        if *candidate == bci && found.replace(*opcode).is_some() {
            return Ok(None);
        }
    }
    Ok(found.filter(|_| source.instruction_bcis.contains(&bci)))
}

/// Checks that the caller's complete physical same-owner invoke inventory matches the census
/// supplied from the same class-file run. This validates inventory completeness only; callers
/// still resolve each requested site against its AST with [`class_source_invoke_ast_sites`].
///
/// `owner` is the class-file internal name (for example `sample/Box`). A key's caller is implicit
/// in `ast`, while every key target must name `owner`. Unknown opcodes, duplicate physical BCIs,
/// incomplete Code, and any missing or additional same-owner call are ordinary refusals (`None`).
pub(crate) fn class_source_same_class_invoke_inventory_matches(
    ast: &ClassSourceMethodAst,
    owner: &[u8],
    expected_sites: &[ClassSourceInvokeKey],
    budget: &mut Budget,
) -> Result<Option<()>, crate::stop::StopReason> {
    let source = &ast.projection;
    if !source.complete_code || source.instruction_bcis.len() != source.instruction_count {
        return Ok(None);
    }

    let scan_items = source
        .instruction_bcis
        .len()
        .saturating_add(source.call_targets.len())
        .saturating_add(expected_sites.len());
    let sort_cost = source
        .call_targets
        .len()
        .saturating_add(expected_sites.len())
        .saturating_mul(
            log2_upper_bound(
                source
                    .call_targets
                    .len()
                    .saturating_add(expected_sites.len()),
            )
            .saturating_add(1),
        )
        .saturating_add(
            source
                .instruction_bcis
                .len()
                .saturating_mul(log2_upper_bound(source.instruction_bcis.len()).saturating_add(1)),
        );
    charge_class_source_metadata(budget, scan_items.saturating_add(sort_cost), None)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(scan_items).unwrap_or(u64::MAX),
        source.instruction_bcis.first().copied(),
    )?;

    let mut instruction_bcis = source.instruction_bcis.clone();
    instruction_bcis.sort_unstable();
    if instruction_bcis.windows(2).any(|pair| pair[0] == pair[1]) {
        return Ok(None);
    }

    let mut actual_sites = Vec::new();
    let mut seen_call_bcis = std::collections::HashSet::with_capacity(source.call_targets.len());
    for (bci, opcode, target) in &source.call_targets {
        crate::stop::poll(budget, Some(*bci))?;
        if !seen_call_bcis.insert(*bci)
            || instruction_bcis.binary_search(bci).is_err()
            || !class_source_invoke_opcode_matches_target(*opcode, target)
        {
            return Ok(None);
        }
        if target.raw_owner().0.as_slice() != owner {
            continue;
        }
        actual_sites.push((*bci, *opcode, target));
    }

    let mut expected = Vec::with_capacity(expected_sites.len());
    for key in expected_sites {
        crate::stop::poll(budget, Some(key.call_bci))?;
        if key.target.raw_owner().0.as_slice() != owner
            || instruction_bcis.binary_search(&key.call_bci).is_err()
            || !class_source_invoke_opcode_matches_target(key.opcode, &key.target)
        {
            return Ok(None);
        }
        expected.push((key.call_bci, key.opcode, &key.target));
    }

    actual_sites.sort_by_key(|site| site.0);
    expected.sort_by_key(|site| site.0);
    if actual_sites.len() != expected.len()
        || expected.windows(2).any(|pair| pair[0].0 == pair[1].0)
        || actual_sites
            .iter()
            .zip(&expected)
            .any(|(actual, expected)| actual != expected)
    {
        return Ok(None);
    }
    Ok(Some(()))
}

fn class_source_invoke_opcode_matches_target(
    opcode: u8,
    target: &crate::facts::CallTarget,
) -> bool {
    matches!(
        (opcode, target.kind()),
        (0xb6, crate::facts::InvokeKind::Virtual)
            | (0xb7, crate::facts::InvokeKind::Special)
            | (0xb8, crate::facts::InvokeKind::Static)
            | (0xb9, crate::facts::InvokeKind::Interface)
    )
}

/// Resolves only the requested physical call sites against this retained AST. The full call census
/// remains the caller's responsibility; a missing, duplicate, folded, or textually mismatched site
/// is an ordinary refusal (`None`).
pub(crate) fn class_source_invoke_ast_sites(
    ast: &ClassSourceMethodAst,
    required_sites: &[ClassSourceInvokeKey],
    budget: &mut Budget,
) -> Result<Option<Vec<ClassSourceInvokeAstSite>>, crate::stop::StopReason> {
    use crate::ast::ExprKind;
    let source = &ast.projection;
    if !source.complete_code || source.instruction_bcis.len() != source.instruction_count {
        return Ok(None);
    }
    if required_sites.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let site_index_cost = required_sites
        .len()
        .saturating_mul(log2_upper_bound(required_sites.len()).saturating_add(1));
    charge_class_source_metadata(budget, site_index_cost, None)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(required_sites.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let mut required_by_bci = std::collections::BTreeMap::<u32, &ClassSourceInvokeKey>::new();
    for key in required_sites {
        if required_by_bci.insert(key.call_bci, key).is_some() {
            return Ok(None);
        }
    }
    let mut result = Vec::with_capacity(required_sites.len());
    for key in required_by_bci.values().copied() {
        crate::stop::poll(budget, Some(key.call_bci))?;
        charge_class_source_ast(source, budget)?;
        charge_class_source_metadata(
            budget,
            source
                .instruction_bcis
                .len()
                .saturating_add(source.call_targets.len()),
            Some(key.call_bci),
        )?;
        if !source.instruction_bcis.contains(&key.call_bci) {
            return Ok(None);
        }
        let target_matches: Vec<_> = source
            .call_targets
            .iter()
            .filter(|(bci, _, _)| *bci == key.call_bci)
            .collect();
        if target_matches.len() != 1
            || target_matches[0].1 != key.opcode
            || target_matches[0].2 != key.target
        {
            return Ok(None);
        }
        let mut matches = Vec::new();
        for_each_statement_expression(&source.program.stmts, &mut |expression| {
            let ExprKind::Call {
                name,
                receiver: _,
                args,
            } = &expression.kind
            else {
                return;
            };
            if expression.origin.primary().bci() != key.call_bci
                || expression
                    .origin
                    .primary()
                    .method()
                    .is_some_and(|method| method != &source.member)
                || name != key.target.name()
                || descriptor_parameter_count(&key.target.raw_descriptor().0) != Some(args.len())
            {
                return;
            }
            matches.push(expression);
        });
        if matches.len() != 1 {
            return Ok(None);
        }
        let expression = matches.pop().expect("one call-site match");
        let ExprKind::Call {
            name,
            receiver,
            args,
        } = &expression.kind
        else {
            unreachable!("the matched node is a call")
        };
        let anchor_count = receiver
            .iter()
            .map(|receiver| class_source_invoke_ast_expression_anchor_count(receiver))
            .chain(
                args.iter()
                    .map(class_source_invoke_ast_expression_anchor_count),
            )
            .fold(0usize, usize::saturating_add);
        let call_expression = expression;
        let wrapper_child_anchor_count = args
            .iter()
            .enumerate()
            .filter_map(|(argument_index, argument)| {
                class_source_exact_reference_presentation_wrapper(
                    source,
                    call_expression,
                    key,
                    argument_index,
                    argument,
                )
                .map(|(_, child)| class_source_invoke_ast_expression_anchor_count(child))
            })
            .fold(0usize, usize::saturating_add);
        charge_class_source_metadata(
            budget,
            anchor_count
                .saturating_add(wrapper_child_anchor_count)
                .saturating_add(key.target.descriptor().len().saturating_mul(args.len())),
            Some(key.call_bci),
        )?;
        let arguments = args
            .iter()
            .enumerate()
            .map(|(argument_index, argument)| {
                class_source_invoke_ast_argument_expression(
                    source,
                    &source.member,
                    call_expression,
                    key,
                    argument_index,
                    argument,
                )
            })
            .collect();
        result.push(ClassSourceInvokeAstSite {
            caller: source.member.clone(),
            key: key.clone(),
            ast_name: name.clone(),
            receiver: receiver
                .as_deref()
                .map(|receiver| class_source_invoke_ast_expression(receiver, &source.member)),
            arguments,
        });
    }
    Ok(Some(result))
}

/// The return of one method descriptor: `None` for a malformed descriptor, `Some(None)` for
/// `void`, `Some(Some(ty))` otherwise.
fn descriptor_return_type(descriptor: &[u8]) -> Option<Option<crate::ast::Type>> {
    let at = descriptor.iter().position(|byte| *byte == b')')? + 1;
    if descriptor.get(at) == Some(&b'V') && at + 1 == descriptor.len() {
        return Some(None);
    }
    let (ty, end) = crate::lambda::parse_type(descriptor, at)?;
    (end == descriptor.len()).then_some(Some(ty))
}

/// Whether a block may move the helper's `return <expr>;` verbatim: the same run's site evidence
/// for exactly this `(use_site, site_cp, bootstrap_index)` must state a SAM method type and an
/// instantiated method type whose returns are both exactly the helper descriptor's return. A value
/// dropped to a void SAM (`TypeConversion::DropToVoid`), a converted return, or absent evidence
/// each makes the moved `return` another program or a compile error, and refuses the block.
fn lambda_block_return_is_identity(
    caller: &LambdaHelperProjectionSource,
    candidate: &ClassSourceLambdaHelperCandidate,
) -> bool {
    let Some(helper_return) = descriptor_return_type(&candidate.helper.descriptor.0) else {
        return false;
    };
    let sites: Vec<_> = caller
        .program
        .lambdas
        .iter()
        .filter(|site| {
            site.use_site == candidate.use_site
                && site.site_cp == candidate.site_cp
                && site.bootstrap_index == candidate.bootstrap_index
        })
        .collect();
    let [site] = sites.as_slice() else {
        return false;
    };
    let sam = site
        .evidence
        .sam_method_type
        .as_ref()
        .and_then(|ty| descriptor_return_type(&ty.0));
    let instantiated = site
        .evidence
        .instantiated_method_type
        .as_ref()
        .and_then(|ty| descriptor_return_type(&ty.0));
    matches!((sam, instantiated), (Some(sam), Some(instantiated)) if helper_return == sam && sam == instantiated)
}

/// Lists every direct AST consumer of a selected call result. Callers join the returned positions
/// with their same-run SSA use census; this function never infers a generic source type from that
/// census or from `Expr::presented`.
pub(crate) fn class_source_invoke_result_uses(
    ast: &ClassSourceMethodAst,
    producer: &ClassSourceInvokeKey,
    field_targets: &[ClassSourceInvokeFieldTarget],
    budget: &mut Budget,
) -> Result<Option<Vec<ClassSourceInvokeResultUse>>, crate::stop::StopReason> {
    use crate::ast::{Expr, ExprKind, Stmt};
    use std::collections::HashMap;

    let source = &ast.projection;
    if !source.complete_code || source.instruction_bcis.len() != source.instruction_count {
        return Ok(None);
    }
    let Some(producer_site) =
        class_source_invoke_ast_sites(ast, std::slice::from_ref(producer), budget)?
    else {
        return Ok(None);
    };
    let _ = producer_site;
    charge_class_source_ast(source, budget)?;
    let mut expression_anchor_count = 0usize;
    let mut descriptor_parse_cost = 0usize;
    for_each_statement_expression(&source.program.stmts, &mut |expression| {
        expression_anchor_count = expression_anchor_count
            .saturating_add(class_source_invoke_ast_expression_anchor_count(expression));
        let ExprKind::Call { name, args, .. } = &expression.kind else {
            return;
        };
        let bci = expression.origin.primary().bci();
        let target_index = source
            .call_targets
            .partition_point(|(call_bci, _, _)| *call_bci < bci);
        if let Some((call_bci, _, target)) = source.call_targets.get(target_index)
            && *call_bci == bci
            && target.name() == name
        {
            descriptor_parse_cost = descriptor_parse_cost
                .saturating_add(target.descriptor().len().saturating_mul(args.len()));
        }
    });
    crate::stop::poll(budget, Some(producer.call_bci))?;
    charge_class_source_metadata(
        budget,
        source
            .call_targets
            .len()
            .saturating_add(field_targets.len())
            .saturating_add(expression_anchor_count)
            .saturating_add(descriptor_parse_cost)
            .saturating_add(
                usize::try_from(program_node_count(&source.program))
                    .unwrap_or(usize::MAX)
                    .saturating_mul(log2_upper_bound(source.call_targets.len()).saturating_add(1)),
            ),
        Some(producer.call_bci),
    )?;
    let mut field_targets_by_site = HashMap::with_capacity(field_targets.len());
    for target in field_targets {
        crate::stop::poll(budget, Some(target.write_bci))?;
        if field_targets_by_site
            .insert(target.write_bci, target.clone())
            .is_some()
        {
            return Ok(None);
        }
    }
    let mut result = Vec::new();

    #[derive(Clone)]
    enum Consumer {
        Return(u32),
        CallArgument(Option<ClassSourceInvokeKey>, usize),
        FieldWrite(Option<ClassSourceInvokeFieldTarget>),
        LocalStore(u32, String),
        Other(u32),
    }

    fn matching_call_target(
        source: &ClassSourceMethodAstSource,
        expression: &Expr,
    ) -> Option<ClassSourceInvokeKey> {
        let ExprKind::Call { name, args, .. } = &expression.kind else {
            return None;
        };
        let bci = expression.origin.primary().bci();
        if expression
            .origin
            .primary()
            .method()
            .is_some_and(|method| method != &source.member)
        {
            return None;
        }
        let index = source
            .call_targets
            .partition_point(|(call_bci, _, _)| *call_bci < bci);
        let (call_bci, opcode, target) = source.call_targets.get(index)?;
        if *call_bci != bci
            || source
                .call_targets
                .get(index + 1)
                .is_some_and(|(next_bci, _, _)| *next_bci == bci)
            || target.name() != name
            || descriptor_parameter_count(&target.raw_descriptor().0) != Some(args.len())
        {
            return None;
        }
        Some(ClassSourceInvokeKey {
            call_bci: bci,
            opcode: *opcode,
            target: target.clone(),
        })
    }

    fn visit_expression(
        source: &ClassSourceMethodAstSource,
        expression: &Expr,
        consumer: Consumer,
        producer: &ClassSourceInvokeKey,
        result: &mut Vec<ClassSourceInvokeResultUse>,
    ) {
        use crate::ast::ExprKind;
        if matches!(&expression.kind, ExprKind::Call { .. })
            && expression.origin.primary().bci() == producer.call_bci
            && matching_call_target(source, expression).as_ref() == Some(producer)
        {
            let kind = match &consumer {
                Consumer::Return(consumer_bci) => ClassSourceInvokeResultUseKind::DirectReturn {
                    consumer_bci: *consumer_bci,
                },
                Consumer::CallArgument(consumer, argument_index) => {
                    ClassSourceInvokeResultUseKind::DirectCallArgument {
                        consumer: consumer.clone(),
                        argument_index: *argument_index,
                    }
                }
                Consumer::FieldWrite(Some(target)) => ClassSourceInvokeResultUseKind::FieldWrite {
                    target: target.clone(),
                },
                Consumer::FieldWrite(None) => ClassSourceInvokeResultUseKind::Other {
                    consumer_bci: expression.origin.primary().bci(),
                },
                Consumer::LocalStore(write_bci, local_name) => {
                    ClassSourceInvokeResultUseKind::LocalStore {
                        write_bci: *write_bci,
                        local_name: local_name.clone(),
                    }
                }
                Consumer::Other(consumer_bci) => ClassSourceInvokeResultUseKind::Other {
                    consumer_bci: *consumer_bci,
                },
            };
            result.push(ClassSourceInvokeResultUse {
                producer: producer.clone(),
                kind,
                expression: class_source_invoke_ast_expression(expression, &source.member),
            });
        }
        match &expression.kind {
            ExprKind::Call { receiver, args, .. } => {
                if let Some(receiver) = receiver {
                    visit_expression(
                        source,
                        receiver,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
                let key = matching_call_target(source, expression);
                for (index, argument) in args.iter().enumerate() {
                    visit_expression(
                        source,
                        argument,
                        Consumer::CallArgument(key.clone(), index),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::New {
                qualifier, args, ..
            } => {
                if let Some(qualifier) = qualifier {
                    visit_expression(
                        source,
                        qualifier,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
                for argument in args {
                    visit_expression(
                        source,
                        argument,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::LocalAssign { value, .. }
            | ExprKind::InstanceOf { value, .. }
            | ExprKind::Lambda {
                body: crate::ast::LambdaBody::Expression(value),
                ..
            }
            | ExprKind::MethodReference {
                qualifier: value, ..
            }
            | ExprKind::Field {
                receiver: value, ..
            }
            | ExprKind::ArrayLength { array: value }
            | ExprKind::PostfixUpdate { target: value, .. }
            | ExprKind::PrefixUpdate { target: value, .. }
            | ExprKind::Not { value }
            | ExprKind::Neg { value } => visit_expression(
                source,
                value,
                Consumer::Other(expression.origin.primary().bci()),
                producer,
                result,
            ),
            // A block body is not one consumed value, so it states no producer/consumer fact.
            ExprKind::Lambda {
                body: crate::ast::LambdaBody::Block(_),
                ..
            } => {}
            ExprKind::ArrayAssign { target, value, .. } => {
                let consumer = Consumer::Other(expression.origin.primary().bci());
                visit_expression(source, target, consumer.clone(), producer, result);
                visit_expression(source, value, consumer, producer, result);
            }
            ExprKind::Cast { value, .. } => {
                let transparent_consumer = match &consumer {
                    Consumer::CallArgument(Some(key), argument_index) => {
                        class_source_expression_reference_presentation_wrapper(
                            source,
                            key,
                            *argument_index,
                            expression,
                        )
                        .is_some()
                    }
                    _ => false,
                };
                visit_expression(
                    source,
                    value,
                    if transparent_consumer {
                        consumer.clone()
                    } else {
                        Consumer::Other(expression.origin.primary().bci())
                    },
                    producer,
                    result,
                );
            }
            ExprKind::Index { array, index }
            | ExprKind::Binary {
                left: array,
                right: index,
                ..
            } => {
                for value in [array.as_ref(), index.as_ref()] {
                    visit_expression(
                        source,
                        value,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::NewArray {
                lengths,
                initializers,
                ..
            } => {
                for value in lengths.iter().chain(initializers.iter().flatten()) {
                    visit_expression(
                        source,
                        value,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::Conditional {
                test,
                when_true,
                when_false,
            } => {
                for value in [test.as_ref(), when_true.as_ref(), when_false.as_ref()] {
                    visit_expression(
                        source,
                        value,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                for value in std::iter::once(selector.as_ref())
                    .chain(arms.iter().map(|arm| &arm.value))
                    .chain(std::iter::once(default.as_ref()))
                {
                    visit_expression(
                        source,
                        value,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::TypeSwitch {
                selector,
                arms,
                default,
            } => {
                for value in std::iter::once(selector.as_ref())
                    .chain(arms.iter().flat_map(|arm| arm.expressions()))
                    .chain(default.as_deref())
                {
                    visit_expression(
                        source,
                        value,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::Concat { parts } => {
                for part in parts {
                    visit_expression(
                        source,
                        &part.value,
                        Consumer::Other(expression.origin.primary().bci()),
                        producer,
                        result,
                    );
                }
            }
            ExprKind::Local(_)
            | ExprKind::Integer(_)
            | ExprKind::IntegerConstantName { .. }
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_)
            | ExprKind::Str(_)
            | ExprKind::Null
            | ExprKind::ClassLiteral { .. }
            | ExprKind::Path(_)
            | ExprKind::QualifiedThis { .. }
            | ExprKind::Super { .. } => {}
        }
    }

    fn visit_statements(
        source: &ClassSourceMethodAstSource,
        statements: &[Stmt],
        producer: &ClassSourceInvokeKey,
        field_targets: &HashMap<u32, ClassSourceInvokeFieldTarget>,
        result: &mut Vec<ClassSourceInvokeResultUse>,
    ) {
        use crate::ast::StmtKind;
        for statement in statements {
            let bci = statement.origin.primary().bci();
            match &statement.kind {
                StmtKind::Return { value: Some(value) } => {
                    visit_expression(source, value, Consumer::Return(bci), producer, result)
                }
                StmtKind::FieldAssign { name, value, .. } => {
                    let target = field_targets
                        .get(&bci)
                        .filter(|target| target.name == JvmBytes::from_unicode(name))
                        .cloned();
                    visit_expression(
                        source,
                        value,
                        Consumer::FieldWrite(target),
                        producer,
                        result,
                    );
                }
                StmtKind::Declare {
                    name,
                    value: Some(value),
                    ..
                }
                | StmtKind::Assign { name, value } => visit_expression(
                    source,
                    value,
                    Consumer::LocalStore(bci, name.clone()),
                    producer,
                    result,
                ),
                StmtKind::Expr(value) | StmtKind::Throw { value } => {
                    visit_expression(source, value, Consumer::Other(bci), producer, result)
                }
                StmtKind::Assert { cond, message } => {
                    visit_expression(source, cond, Consumer::Other(bci), producer, result);
                    if let Some(message) = message {
                        visit_expression(source, message, Consumer::Other(bci), producer, result);
                    }
                }
                StmtKind::IndexAssign {
                    array,
                    index,
                    value,
                    ..
                } => {
                    for value in [array, index, value] {
                        visit_expression(source, value, Consumer::Other(bci), producer, result);
                    }
                }
                StmtKind::ConstructorCall { args, .. } => {
                    for argument in args {
                        visit_expression(source, argument, Consumer::Other(bci), producer, result);
                    }
                }
                StmtKind::Return { value: None }
                | StmtKind::Break { .. }
                | StmtKind::Continue { .. }
                | StmtKind::Fallback { .. } => {}
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    visit_expression(source, cond, Consumer::Other(bci), producer, result);
                    visit_statements(source, then_body, producer, field_targets, result);
                    visit_statements(source, else_body, producer, field_targets, result);
                }
                StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
                    visit_expression(source, cond, Consumer::Other(bci), producer, result);
                    visit_statements(source, body, producer, field_targets, result);
                }
                StmtKind::For {
                    init,
                    cond,
                    update,
                    body,
                    ..
                } => {
                    visit_statements(
                        source,
                        std::slice::from_ref(init),
                        producer,
                        field_targets,
                        result,
                    );
                    visit_expression(source, cond, Consumer::Other(bci), producer, result);
                    visit_statements(
                        source,
                        std::slice::from_ref(update),
                        producer,
                        field_targets,
                        result,
                    );
                    visit_statements(source, body, producer, field_targets, result);
                }
                StmtKind::ForEach { iterable, body, .. } => {
                    visit_expression(source, iterable, Consumer::Other(bci), producer, result);
                    visit_statements(source, body, producer, field_targets, result);
                }
                StmtKind::Switch { value, arms } => {
                    visit_expression(source, value, Consumer::Other(bci), producer, result);
                    for arm in arms {
                        visit_statements(source, &arm.body, producer, field_targets, result);
                    }
                }
                StmtKind::Try {
                    resources,
                    catches,
                    body,
                    finally_body,
                } => {
                    for resource in resources {
                        visit_expression(
                            source,
                            &resource.value,
                            Consumer::Other(bci),
                            producer,
                            result,
                        );
                    }
                    visit_statements(source, body, producer, field_targets, result);
                    for catch in catches {
                        visit_statements(source, &catch.body, producer, field_targets, result);
                    }
                    if let Some(finally_body) = finally_body {
                        visit_statements(source, finally_body, producer, field_targets, result);
                    }
                }
                StmtKind::Synchronized { lock, body } => {
                    visit_expression(source, lock, Consumer::Other(bci), producer, result);
                    visit_statements(source, body, producer, field_targets, result);
                }
                StmtKind::Declare { value: None, .. } => {}
            }
        }
    }

    visit_statements(
        source,
        &source.program.stmts,
        producer,
        &field_targets_by_site,
        &mut result,
    );
    Ok(Some(result))
}

/// Captures only return, condition, throw, direct invocation-statement, and field-write consumer
/// positions the same-class generic proof can use. `None` explicitly refuses an unmodeled
/// statement or try shape; this is not a second control-flow representation and it never replaces
/// the original AST.
pub(crate) fn class_source_method_body_consumers(
    ast: &ClassSourceMethodAst,
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodBodyConsumers>, crate::stop::StopReason> {
    use crate::ast::{Stmt, StmtKind};

    if !ast.projection.complete_code
        || ast.projection.instruction_bcis.len() != ast.projection.instruction_count
        || ast.projection.program.ragged
        || !ast.projection.program.field_increments.is_empty()
        || !ast.projection.program.lambdas.is_empty()
        || !ast.projection.program.accessors.is_empty()
        || !ast.projection.program.array_constructor_sites.is_empty()
        || !ast.projection.program.lambda_refusals.is_empty()
        || !ast.projection.program.accessor_refusals.is_empty()
    {
        return Ok(None);
    }
    charge_class_source_ast(&ast.projection, budget)?;

    fn append_consumer(
        statement_bci: u32,
        expression: &crate::ast::Expr,
        member: &PhysicalMethodId,
        catch_scopes: &[ClassSourceAstCatchScope],
        output: &mut Vec<ClassSourceAstBodyConsumer>,
        budget: &mut Budget,
    ) -> Result<(), crate::stop::StopReason> {
        charge_class_source_metadata(
            budget,
            class_source_invoke_ast_expression_anchor_count(expression)
                .saturating_add(catch_scopes.len())
                .saturating_add(1),
            Some(statement_bci),
        )?;
        output.push(ClassSourceAstBodyConsumer {
            bci: statement_bci,
            expression: class_source_invoke_ast_expression(expression, member),
            catch_scopes: catch_scopes.to_vec(),
        });
        Ok(())
    }

    fn is_exact_invocation_statement(
        source: &ClassSourceMethodAstSource,
        statement_bci: u32,
        expression: &crate::ast::Expr,
        budget: &mut Budget,
    ) -> Result<bool, crate::stop::StopReason> {
        let crate::ast::ExprKind::Call { name, args, .. } = &expression.kind else {
            return Ok(false);
        };
        let call_bci = expression.origin.primary().bci();
        if statement_bci != call_bci
            || expression
                .origin
                .primary()
                .method()
                .is_some_and(|method| method != &source.member)
        {
            return Ok(false);
        }
        crate::stop::poll(budget, Some(call_bci))?;
        charge_class_source_metadata(
            budget,
            source
                .instruction_bcis
                .len()
                .saturating_add(source.call_targets.len()),
            Some(call_bci),
        )?;
        if source
            .instruction_bcis
            .iter()
            .filter(|bci| **bci == call_bci)
            .count()
            != 1
        {
            return Ok(false);
        }
        let mut target = None;
        for (bci, opcode, candidate) in &source.call_targets {
            if *bci == call_bci {
                if target.is_some() {
                    return Ok(false);
                }
                target = Some((*opcode, candidate));
            }
        }
        let Some((opcode, target)) = target else {
            return Ok(false);
        };
        let opcode_matches_kind = matches!(
            (opcode, target.kind()),
            (0xb6, crate::facts::InvokeKind::Virtual)
                | (0xb7, crate::facts::InvokeKind::Special)
                | (0xb8, crate::facts::InvokeKind::Static)
                | (0xb9, crate::facts::InvokeKind::Interface)
        );
        Ok(opcode_matches_kind
            && target.name() == name.as_str()
            && descriptor_parameter_count(&target.raw_descriptor().0) == Some(args.len()))
    }

    fn visit(
        statements: &[Stmt],
        source: &ClassSourceMethodAstSource,
        member: &PhysicalMethodId,
        catch_scopes: &mut Vec<ClassSourceAstCatchScope>,
        result: &mut ClassSourceMethodBodyConsumers,
        budget: &mut Budget,
    ) -> Result<bool, crate::stop::StopReason> {
        for statement in statements {
            let bci = statement.origin.primary().bci();
            charge_class_source_metadata(budget, 1, Some(bci))?;
            match &statement.kind {
                StmtKind::Return { value: Some(value) } => {
                    append_consumer(
                        bci,
                        value,
                        member,
                        catch_scopes,
                        &mut result.returns,
                        budget,
                    )?;
                }
                StmtKind::Return { value: None } => {
                    charge_class_source_metadata(budget, 1, Some(bci))?;
                    result.return_void_bcis.push(bci);
                }
                StmtKind::Throw { value } => {
                    append_consumer(bci, value, member, catch_scopes, &mut result.throws, budget)?;
                }
                StmtKind::Expr(expression)
                    if is_exact_invocation_statement(source, bci, expression, budget)? =>
                {
                    append_consumer(
                        bci,
                        expression,
                        member,
                        catch_scopes,
                        &mut result.invocation_statements,
                        budget,
                    )?;
                }
                StmtKind::ConstructorCall { target, args } => {
                    let arguments = args
                        .iter()
                        .map(class_source_invoke_ast_expression_anchor_count)
                        .fold(0usize, usize::saturating_add);
                    charge_class_source_metadata(
                        budget,
                        arguments
                            .saturating_add(catch_scopes.len())
                            .saturating_add(1),
                        Some(bci),
                    )?;
                    result
                        .constructor_calls
                        .push(ClassSourceAstConstructorCallConsumer {
                            bci,
                            target: *target,
                            arguments: args
                                .iter()
                                .map(|argument| {
                                    class_source_invoke_ast_expression(argument, member)
                                })
                                .collect(),
                            catch_scopes: catch_scopes.to_vec(),
                        });
                }
                StmtKind::FieldAssign {
                    receiver,
                    name,
                    op,
                    value,
                } => {
                    let expression_anchors = receiver
                        .iter()
                        .map(class_source_invoke_ast_expression_anchor_count)
                        .fold(
                            class_source_invoke_ast_expression_anchor_count(value),
                            usize::saturating_add,
                        );
                    charge_class_source_metadata(
                        budget,
                        expression_anchors
                            .saturating_add(catch_scopes.len())
                            .saturating_add(2),
                        Some(bci),
                    )?;
                    result.field_writes.push(ClassSourceAstFieldWriteConsumer {
                        bci,
                        name: name.clone(),
                        op: *op,
                        receiver: receiver
                            .as_ref()
                            .map(|receiver| class_source_invoke_ast_expression(receiver, member)),
                        value: class_source_invoke_ast_expression(value, member),
                        catch_scopes: catch_scopes.to_vec(),
                    });
                }
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    append_consumer(
                        bci,
                        cond,
                        member,
                        catch_scopes,
                        &mut result.conditions,
                        budget,
                    )?;
                    if !visit(then_body, source, member, catch_scopes, result, budget)?
                        || !visit(else_body, source, member, catch_scopes, result, budget)?
                    {
                        return Ok(false);
                    }
                }
                StmtKind::Try {
                    resources,
                    catches,
                    body,
                    finally_body,
                } => {
                    if !resources.is_empty() || finally_body.is_some() {
                        return Ok(false);
                    }
                    if !visit(body, source, member, catch_scopes, result, budget)? {
                        return Ok(false);
                    }
                    for catch in catches {
                        charge_class_source_metadata(budget, 3, Some(bci))?;
                        catch_scopes.push(ClassSourceAstCatchScope {
                            try_bci: bci,
                            exception_type: catch.ty.clone(),
                            local_name: catch.name.clone(),
                        });
                        let supported =
                            visit(&catch.body, source, member, catch_scopes, result, budget)?;
                        catch_scopes.pop();
                        if !supported {
                            return Ok(false);
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    let mut result = ClassSourceMethodBodyConsumers {
        init_record: {
            if let Some(record) = &ast.projection.generic_call_init {
                charge_class_source_metadata(
                    budget,
                    1usize
                        .saturating_add(record.class.as_ref().map_or(0, String::len))
                        .saturating_add(record.declared.as_ref().map_or(0, String::len)),
                    record.bci,
                )?;
            }
            ast.projection.generic_call_init.clone()
        },
        returns: Vec::new(),
        conditions: Vec::new(),
        throws: Vec::new(),
        invocation_statements: Vec::new(),
        field_writes: Vec::new(),
        constructor_calls: Vec::new(),
        return_void_bcis: Vec::new(),
    };
    if !visit(
        &ast.projection.program.stmts,
        &ast.projection,
        &ast.projection.member,
        &mut Vec::new(),
        &mut result,
        budget,
    )? {
        return Ok(None);
    }
    Ok(Some(result))
}

#[cfg(test)]
fn project_class_source_invoke_argument_casts(
    ast: &ClassSourceMethodAst,
    edits: &[ClassSourceInvokeArgumentCast],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    project_class_source_generic_edits(ast, &[], edits, budget)
}

#[cfg(test)]
fn project_class_source_invoke_argument_edits(
    ast: &ClassSourceMethodAst,
    removals: &[ClassSourceInvokeArgumentPresentationCast],
    edits: &[ClassSourceInvokeArgumentCast],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    project_class_source_generic_edits(ast, removals, edits, budget)
}

/// Applies caller-selected argument edits in one retained-AST transaction.
pub(crate) fn project_class_source_generic_edits(
    ast: &ClassSourceMethodAst,
    removals: &[ClassSourceInvokeArgumentPresentationCast],
    edits: &[ClassSourceInvokeArgumentCast],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    use crate::ast::{Expr, ExprKind, Type};

    if edits.is_empty() && removals.is_empty() {
        return Ok(Some(ast.clone()));
    }
    let total_edits = edits.len().saturating_add(removals.len());
    let first_edit_bci = edits
        .first()
        .map(|edit| edit.call_bci)
        .or_else(|| removals.first().map(|edit| edit.call_bci));
    let grouping_cost = total_edits.saturating_mul(log2_upper_bound(total_edits).saturating_add(1));
    charge_class_source_metadata(budget, grouping_cost, first_edit_bci)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(total_edits).unwrap_or(u64::MAX),
        first_edit_bci,
    )?;
    if edits
        .iter()
        .any(|edit| !matches!(&edit.ty, Type::Reference(_)))
    {
        return Ok(None);
    }

    let mut sites_by_bci = std::collections::BTreeMap::new();
    let mut edited_arguments = std::collections::HashSet::with_capacity(total_edits);
    let mut removed_arguments = std::collections::HashSet::with_capacity(removals.len());
    for removal in removals {
        let key = ClassSourceInvokeKey {
            call_bci: removal.call_bci,
            opcode: removal.opcode,
            target: removal.target.clone(),
        };
        if let Some(existing) = sites_by_bci.get(&removal.call_bci) {
            if existing != &key {
                return Ok(None);
            }
        } else {
            sites_by_bci.insert(removal.call_bci, key);
        }
        if !removed_arguments.insert((removal.call_bci, removal.argument_index)) {
            return Ok(None);
        }
    }
    for edit in edits {
        let key = ClassSourceInvokeKey {
            call_bci: edit.call_bci,
            opcode: edit.opcode,
            target: edit.target.clone(),
        };
        if let Some(existing) = sites_by_bci.get(&edit.call_bci) {
            if existing != &key {
                return Ok(None);
            }
        } else {
            sites_by_bci.insert(edit.call_bci, key);
        }
        if !edited_arguments.insert((edit.call_bci, edit.argument_index)) {
            return Ok(None);
        }
    }
    let sites: Vec<_> = sites_by_bci.values().cloned().collect();
    if class_source_invoke_ast_sites(ast, &sites, budget)?.is_none() {
        return Ok(None);
    }
    charge_class_source_ast(&ast.projection, budget)?;
    let source_metadata_items = ast
        .projection
        .source_names()
        .inner_classes
        .len()
        .saturating_add(ast.projection.parameter_names.len())
        .saturating_add(ast.projection.parameter_slots.len())
        .saturating_add(ast.projection.instruction_bcis.len())
        .saturating_add(ast.projection.call_targets.len())
        .saturating_add(
            ast.projection
                .generic_call_init
                .as_ref()
                .map_or(0, |record| {
                    1usize
                        .saturating_add(record.class.as_ref().map_or(0, String::len))
                        .saturating_add(record.declared.as_ref().map_or(0, String::len))
                }),
        )
        .saturating_add(1);
    charge_class_source_metadata(budget, source_metadata_items, first_edit_bci)?;
    let mut edits_by_bci = std::collections::HashMap::<u32, Vec<usize>>::new();
    for (index, edit) in edits.iter().enumerate() {
        edits_by_bci.entry(edit.call_bci).or_default().push(index);
    }
    let mut removals_by_bci = std::collections::HashMap::<u32, Vec<usize>>::new();
    for (index, removal) in removals.iter().enumerate() {
        removals_by_bci
            .entry(removal.call_bci)
            .or_default()
            .push(index);
    }
    let mut program = ast.projection.program.clone();
    let mut matched = vec![0usize; edits.len()];
    let mut removed = vec![0usize; removals.len()];
    for_each_statement_expression_mut(&mut program.stmts, &mut |expression| {
        let ExprKind::Call { name, args, .. } = &mut expression.kind else {
            return;
        };
        let bci = expression.origin.primary().bci();
        if expression
            .origin
            .primary()
            .method()
            .is_some_and(|method| method != &ast.projection.member)
        {
            return;
        }
        let Some(site_key) = sites_by_bci.get(&bci) else {
            return;
        };
        if name != site_key.target.name()
            || descriptor_parameter_count(&site_key.target.raw_descriptor().0) != Some(args.len())
        {
            return;
        }
        if let Some(indices) = removals_by_bci.get(&bci) {
            for index in indices {
                let removal = &removals[*index];
                if site_key.opcode != removal.opcode
                    || site_key.target != removal.target
                    || removal.argument_index >= args.len()
                {
                    continue;
                }
                let argument = &mut args[removal.argument_index];
                if class_source_expression_reference_presentation_wrapper(
                    &ast.projection,
                    site_key,
                    removal.argument_index,
                    argument,
                )
                .is_none()
                {
                    continue;
                }
                let original_origin = argument.origin.clone();
                let old = std::mem::replace(argument, Expr::new(ExprKind::Null, original_origin));
                let ExprKind::Cast { value, .. } = old.kind else {
                    unreachable!("the wrapper predicate requires a cast")
                };
                *argument = *value;
                removed[*index] += 1;
            }
        }
        let Some(indices) = edits_by_bci.get(&bci) else {
            return;
        };
        for index in indices {
            let edit = &edits[*index];
            if site_key.call_bci != bci
                || site_key.opcode != edit.opcode
                || site_key.target != edit.target
                || name != edit.target.name()
                || descriptor_parameter_count(&edit.target.raw_descriptor().0) != Some(args.len())
                || edit.argument_index >= args.len()
            {
                continue;
            }
            let argument = &mut args[edit.argument_index];
            // Do not stack presentation casts on an already transformed/ambiguous source node.
            if matches!(&argument.kind, ExprKind::Cast { .. }) {
                matched[*index] = usize::MAX;
                continue;
            }
            let original_origin = argument.origin.clone();
            let old =
                std::mem::replace(argument, Expr::new(ExprKind::Null, original_origin.clone()));
            *argument = Expr::new(
                ExprKind::Cast {
                    ty: edit.ty.clone(),
                    value: Box::new(old),
                    source_type_name: None,
                },
                original_origin,
            );
            matched[*index] += 1;
        }
    });
    if matched.iter().any(|count| *count != 1) || removed.iter().any(|count| *count != 1) {
        return Ok(None);
    }
    Ok(Some(class_source_method_ast_with_program(ast, program)))
}

/// Renames the proved ordinary direct calls of one retained AST in one transaction (P06).
///
/// Each alias is located by its exact physical invocation — the [`ClassSourceInvokeKey`] a
/// preceding IR scan supplied: caller-owned primary BCI, opcode and call target — through
/// [`class_source_invoke_ast_sites`], which admits one AST call per key whose name and argument
/// count state that target and refuses a same-named overload, another owner, or a node anchored in
/// another member at the same BCI. Only the matched call's name changes; receiver, arguments and
/// every anchor stay as the run wrote them. `None` is a refusal with nothing applied; a stop is
/// `Err`.
fn project_class_source_invoke_aliases(
    ast: &ClassSourceMethodAst,
    aliases: &[(ClassSourceInvokeKey, String)],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, StopReason> {
    use crate::ast::ExprKind;
    if aliases.is_empty() {
        return Ok(Some(ast.clone()));
    }
    let first_bci = aliases[0].0.call_bci;
    let grouping_cost = aliases
        .len()
        .saturating_mul(log2_upper_bound(aliases.len()).saturating_add(1));
    charge_class_source_metadata(budget, grouping_cost, Some(first_bci))?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(aliases.len()).unwrap_or(u64::MAX),
        Some(first_bci),
    )?;
    // One alias per physical call: a second alias on the same BCI, whichever name it carries,
    // would make the edit ambiguous.
    let mut alias_by_bci = std::collections::BTreeMap::<u32, (usize, &ClassSourceInvokeKey)>::new();
    for (index, (key, to)) in aliases.iter().enumerate() {
        if alias_by_bci.insert(key.call_bci, (index, key)).is_some() || to == key.target.name() {
            return Ok(None);
        }
    }
    let keys: Vec<ClassSourceInvokeKey> = alias_by_bci
        .values()
        .map(|(_, key)| (*key).clone())
        .collect();
    if class_source_invoke_ast_sites(ast, &keys, budget)?.is_none() {
        return Ok(None);
    }
    charge_class_source_ast(&ast.projection, budget)?;
    let mut program = ast.projection.program.clone();
    let mut matched = vec![0usize; aliases.len()];
    for_each_statement_expression_mut(&mut program.stmts, &mut |expression| {
        let ExprKind::Call { name, args, .. } = &mut expression.kind else {
            return;
        };
        let bci = expression.origin.primary().bci();
        if expression
            .origin
            .primary()
            .method()
            .is_some_and(|method| method != &ast.projection.member)
        {
            return;
        }
        let Some((index, key)) = alias_by_bci.get(&bci).copied() else {
            return;
        };
        if name != key.target.name()
            || descriptor_parameter_count(&key.target.raw_descriptor().0) != Some(args.len())
        {
            return;
        }
        *name = aliases[index].1.clone();
        matched[index] += 1;
    });
    if matched.iter().any(|count| *count != 1) {
        return Ok(None);
    }
    Ok(Some(class_source_method_ast_with_program(ast, program)))
}

/// The same retained AST with another program, keeping every other fact of the run as it is.
fn class_source_method_ast_with_program(
    ast: &ClassSourceMethodAst,
    program: build::Program,
) -> ClassSourceMethodAst {
    ClassSourceMethodAst {
        projection: std::sync::Arc::new(ClassSourceMethodAstSource {
            program,
            declared_types: ast.projection.declared_types.clone(),
            declared_types_cause: ast.projection.declared_types_cause,
            member: ast.projection.member.clone(),
            declaring_class: ast.projection.declaring_class.clone(),
            parameter_names: ast.projection.parameter_names.clone(),
            parameter_slots: ast.projection.parameter_slots.clone(),
            complete_code: ast.projection.complete_code,
            has_exception_handlers: ast.projection.has_exception_handlers,
            instruction_count: ast.projection.instruction_count,
            instruction_bcis: ast.projection.instruction_bcis.clone(),
            instruction_opcodes: ast.projection.instruction_opcodes.clone(),
            call_targets: ast.projection.call_targets.clone(),
            anonymous_constructor_initializer_bci: ast
                .projection
                .anonymous_constructor_initializer_bci
                .clone(),
            generic_call_init: ast.projection.generic_call_init.clone(),
            instance_field_write_evidence: ast.projection.instance_field_write_evidence.clone(),
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        }),
    }
}

/// Lists real declarations from the retained AST, with the container anchors that distinguish
/// same-named locals in different lexical scopes.
pub(crate) fn class_source_local_declarations(
    ast: &ClassSourceMethodAst,
    budget: &mut Budget,
) -> Result<Option<Vec<ClassSourceAstLocalDeclaration>>, crate::stop::StopReason> {
    use crate::ast::{Stmt, StmtKind};

    if !ast.projection.complete_code {
        return Ok(None);
    }
    charge_class_source_ast(&ast.projection, budget)?;
    fn visit(
        statements: &[Stmt],
        member: &PhysicalMethodId,
        scopes: &mut Vec<ClassSourceAstAnchor>,
        declarations: &mut Vec<ClassSourceAstLocalDeclaration>,
        budget: &mut Budget,
    ) -> Result<(), crate::stop::StopReason> {
        for statement in statements {
            let bci = statement.origin.primary().bci();
            charge_class_source_metadata(budget, 1, Some(bci))?;
            match &statement.kind {
                StmtKind::Declare {
                    ty,
                    source_type_name,
                    name,
                    ..
                } => {
                    charge_class_source_metadata(
                        budget,
                        scopes.len().saturating_add(1),
                        Some(bci),
                    )?;
                    declarations.push(ClassSourceAstLocalDeclaration {
                        bci,
                        name: name.clone(),
                        ty: ty.clone(),
                        source_type_name: source_type_name.clone(),
                        scope_anchors: scopes.clone(),
                    });
                }
                StmtKind::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    scopes.push(class_source_ast_anchor(statement.origin.primary(), member));
                    visit(then_body, member, scopes, declarations, budget)?;
                    visit(else_body, member, scopes, declarations, budget)?;
                    scopes.pop();
                }
                StmtKind::While { body, .. }
                | StmtKind::DoWhile { body, .. }
                | StmtKind::Synchronized { body, .. } => {
                    scopes.push(class_source_ast_anchor(statement.origin.primary(), member));
                    visit(body, member, scopes, declarations, budget)?;
                    scopes.pop();
                }
                StmtKind::ForEach { ty, name, body, .. } => {
                    charge_class_source_metadata(
                        budget,
                        scopes.len().saturating_add(1),
                        Some(bci),
                    )?;
                    declarations.push(ClassSourceAstLocalDeclaration {
                        bci,
                        name: name.clone(),
                        ty: ty.clone(),
                        source_type_name: None,
                        scope_anchors: scopes.clone(),
                    });
                    scopes.push(class_source_ast_anchor(statement.origin.primary(), member));
                    visit(body, member, scopes, declarations, budget)?;
                    scopes.pop();
                }
                StmtKind::For {
                    init, update, body, ..
                } => {
                    scopes.push(class_source_ast_anchor(statement.origin.primary(), member));
                    visit(
                        std::slice::from_ref(init),
                        member,
                        scopes,
                        declarations,
                        budget,
                    )?;
                    visit(
                        std::slice::from_ref(update),
                        member,
                        scopes,
                        declarations,
                        budget,
                    )?;
                    visit(body, member, scopes, declarations, budget)?;
                    scopes.pop();
                }
                StmtKind::Switch { arms, .. } => {
                    scopes.push(class_source_ast_anchor(statement.origin.primary(), member));
                    for arm in arms {
                        visit(&arm.body, member, scopes, declarations, budget)?;
                    }
                    scopes.pop();
                }
                StmtKind::Try {
                    resources,
                    catches,
                    body,
                    finally_body,
                } => {
                    for resource in resources {
                        charge_class_source_metadata(
                            budget,
                            scopes.len().saturating_add(1),
                            Some(bci),
                        )?;
                        declarations.push(ClassSourceAstLocalDeclaration {
                            bci,
                            name: resource.name.clone(),
                            ty: resource.ty.clone(),
                            source_type_name: None,
                            scope_anchors: scopes.clone(),
                        });
                    }
                    scopes.push(class_source_ast_anchor(statement.origin.primary(), member));
                    visit(body, member, scopes, declarations, budget)?;
                    for catch in catches {
                        charge_class_source_metadata(
                            budget,
                            scopes.len().saturating_add(1),
                            Some(bci),
                        )?;
                        declarations.push(ClassSourceAstLocalDeclaration {
                            bci,
                            name: catch.name.clone(),
                            ty: crate::ast::Type::Reference(catch.ty.clone()),
                            source_type_name: None,
                            scope_anchors: scopes.clone(),
                        });
                        visit(&catch.body, member, scopes, declarations, budget)?;
                    }
                    if let Some(finally_body) = finally_body {
                        visit(finally_body, member, scopes, declarations, budget)?;
                    }
                    scopes.pop();
                }
                _ => {}
            }
        }
        Ok(())
    }
    let mut declarations = Vec::new();
    visit(
        &ast.projection.program.stmts,
        &ast.projection.member,
        &mut Vec::new(),
        &mut declarations,
        budget,
    )?;
    Ok(Some(declarations))
}

/// Returns only unambiguous emitted formal names with their physical local slots.
pub(crate) fn class_source_method_formal_names(
    ast: &ClassSourceMethodAst,
    budget: &mut Budget,
) -> Result<Option<Vec<ClassSourceMethodFormalName>>, crate::stop::StopReason> {
    if ast.projection.parameter_slots.len() != ast.projection.parameter_names.len() {
        return Ok(None);
    }
    charge_class_source_metadata(
        budget,
        ast.projection.parameter_slots.len(),
        ast.projection.instruction_bcis.first().copied(),
    )?;
    Ok(Some(
        ast.projection
            .parameter_slots
            .iter()
            .copied()
            .zip(ast.projection.parameter_names.iter())
            .filter_map(|(slot, name)| {
                name.as_ref().map(|name| ClassSourceMethodFormalName {
                    slot,
                    name: name.clone(),
                })
            })
            .collect(),
    ))
}

fn charge_class_source_ast(
    source: &ClassSourceMethodAstSource,
    budget: &mut Budget,
) -> Result<(), crate::stop::StopReason> {
    let first_bci = source
        .program
        .stmts
        .first()
        .map(|stmt| stmt.origin.primary().bci());
    crate::stop::poll(budget, first_bci)?;
    let node_count = program_node_count(&source.program).saturating_add(
        source
            .instance_field_write_evidence
            .as_ref()
            .map_or(0, |items| {
                u64::try_from(items.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(items.iter().fold(0u64, |total, item| {
                        total.saturating_add(
                            u64::try_from(
                                item.owner.0.len() + item.name.0.len() + item.descriptor.0.len(),
                            )
                            .unwrap_or(u64::MAX),
                        )
                    }))
            }),
    );
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        node_count,
        first_bci,
    )?;
    crate::stop::poll(budget, source.instruction_bcis.first().copied())
}

fn charge_class_source_metadata(
    budget: &mut Budget,
    items: usize,
    bci: Option<u32>,
) -> Result<(), crate::stop::StopReason> {
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(items).unwrap_or(u64::MAX),
        bci,
    )?;
    crate::stop::poll(budget, bci)
}

fn log2_upper_bound(items: usize) -> usize {
    if items <= 1 {
        0
    } else {
        usize::BITS as usize - (items - 1).leading_zeros() as usize
    }
}

fn class_source_invoke_ast_expression(
    expression: &crate::ast::Expr,
    member: &PhysicalMethodId,
) -> ClassSourceInvokeAstExpression {
    use crate::ast::ExprKind;

    ClassSourceInvokeAstExpression {
        primary: class_source_ast_anchor(expression.origin.primary(), member),
        derived: expression
            .origin
            .derived()
            .iter()
            .map(|origin| class_source_ast_anchor(origin, member))
            .collect(),
        direct_local_name: match &expression.kind {
            crate::ast::ExprKind::Local(name) => Some(name.clone()),
            _ => None,
        },
        null_literal: matches!(&expression.kind, crate::ast::ExprKind::Null),
        shape: match &expression.kind {
            ExprKind::Local(_) => ClassSourceAstExpressionShape::Local,
            ExprKind::Null => ClassSourceAstExpressionShape::Null,
            ExprKind::New {
                ty,
                qualifier,
                args,
                ..
            } => ClassSourceAstExpressionShape::New {
                ty: ty.clone(),
                argument_count: args.len(),
                qualified: qualifier.is_some(),
            },
            ExprKind::Call { name, args, .. } => ClassSourceAstExpressionShape::Call {
                name: name.clone(),
                argument_count: args.len(),
            },
            ExprKind::Not { value } => match &value.kind {
                ExprKind::Local(local_name) => ClassSourceAstExpressionShape::BooleanNotLocal {
                    local_name: local_name.clone(),
                    primary: Box::new(class_source_ast_anchor(value.origin.primary(), member)),
                    derived: value
                        .origin
                        .derived()
                        .iter()
                        .map(|origin| class_source_ast_anchor(origin, member))
                        .collect(),
                    presented_type: value.presented.clone(),
                },
                _ => ClassSourceAstExpressionShape::Other,
            },
            ExprKind::Cast { .. } => ClassSourceAstExpressionShape::Cast,
            ExprKind::Integer(_)
            | ExprKind::IntegerConstantName { .. }
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_)
            | ExprKind::ClassLiteral { .. } => ClassSourceAstExpressionShape::Literal,
            ExprKind::Str(_) => ClassSourceAstExpressionShape::StringLiteral,
            _ => ClassSourceAstExpressionShape::Other,
        },
        presented_type: expression.presented.clone(),
        presentation_wrapper: None,
    }
}

fn class_source_invoke_ast_argument_expression(
    source: &ClassSourceMethodAstSource,
    member: &PhysicalMethodId,
    call_expression: &crate::ast::Expr,
    key: &ClassSourceInvokeKey,
    argument_index: usize,
    argument: &crate::ast::Expr,
) -> ClassSourceInvokeAstExpression {
    let mut fact = class_source_invoke_ast_expression(argument, member);
    if let Some((ty, child)) = class_source_exact_reference_presentation_wrapper(
        source,
        call_expression,
        key,
        argument_index,
        argument,
    ) {
        fact.presentation_wrapper = Some(ClassSourceAstPresentationWrapper {
            ty: ty.clone(),
            child: Box::new(class_source_invoke_ast_expression(child, member)),
        });
    }
    fact
}

fn class_source_exact_reference_presentation_wrapper<'a>(
    source: &ClassSourceMethodAstSource,
    call_expression: &crate::ast::Expr,
    key: &ClassSourceInvokeKey,
    argument_index: usize,
    argument: &'a crate::ast::Expr,
) -> Option<(&'a crate::ast::Type, &'a crate::ast::Expr)> {
    use crate::ast::{ExprKind, Type};
    let ExprKind::Call { name, args, .. } = &call_expression.kind else {
        return None;
    };
    if call_expression.origin.primary().bci() != key.call_bci
        || call_expression
            .origin
            .primary()
            .method()
            .is_some_and(|method| method != &source.member)
        || name != key.target.name()
        || args
            .get(argument_index)
            .is_none_or(|candidate| !std::ptr::eq(candidate, argument))
    {
        return None;
    }
    let target_index = source
        .call_targets
        .partition_point(|(bci, _, _)| *bci < key.call_bci);
    let (call_bci, opcode, target) = source.call_targets.get(target_index)?;
    if *call_bci != key.call_bci || *opcode != key.opcode || target != &key.target {
        return None;
    }
    let required_type =
        class_source_descriptor_reference_parameter(&target.raw_descriptor().0, argument_index)?;
    let ExprKind::Cast {
        ty,
        value,
        source_type_name: None,
    } = &argument.kind
    else {
        return None;
    };
    if ty != &Type::Reference(required_type)
        || argument.presented.as_ref() != Some(ty)
        || !matches!(
            &value.kind,
            ExprKind::Call { .. } | ExprKind::Null | ExprKind::Local(_)
        )
        || argument.origin.primary() != value.origin.primary()
        || !class_source_origin_belongs_to_method(argument.origin.primary(), &source.member)
        || argument.origin.derived().len() != value.origin.derived().len().saturating_add(1)
        || &argument.origin.derived()[..value.origin.derived().len()] != value.origin.derived()
    {
        return None;
    }
    let wrapper_anchor = argument.origin.derived().last()?;
    if wrapper_anchor.bci() != key.call_bci
        || wrapper_anchor.provenance() != crate::source_map::Provenance::Derived
        || wrapper_anchor.method().is_some()
    {
        return None;
    }
    if value.origin.derived().iter().any(|origin| {
        origin.bci() == key.call_bci
            || !class_source_origin_belongs_to_method(origin, &source.member)
    }) {
        return None;
    }
    Some((ty, value))
}

fn class_source_expression_reference_presentation_wrapper<'a>(
    source: &ClassSourceMethodAstSource,
    key: &ClassSourceInvokeKey,
    argument_index: usize,
    argument: &'a crate::ast::Expr,
) -> Option<&'a crate::ast::Expr> {
    use crate::ast::{ExprKind, Type};
    if !source.instruction_bcis.contains(&key.call_bci) {
        return None;
    }
    let target_index = source
        .call_targets
        .partition_point(|(bci, _, _)| *bci < key.call_bci);
    let (call_bci, opcode, target) = source.call_targets.get(target_index)?;
    if *call_bci != key.call_bci
        || *opcode != key.opcode
        || target != &key.target
        || source
            .call_targets
            .get(target_index + 1)
            .is_some_and(|(next_bci, _, _)| *next_bci == key.call_bci)
    {
        return None;
    }
    let ExprKind::Cast {
        ty,
        value,
        source_type_name: None,
    } = &argument.kind
    else {
        return None;
    };
    let required_type = class_source_descriptor_reference_parameter(
        &key.target.raw_descriptor().0,
        argument_index,
    )?;
    if ty != &Type::Reference(required_type)
        || argument.presented.as_ref() != Some(ty)
        || !matches!(
            &value.kind,
            ExprKind::Call { .. } | ExprKind::Null | ExprKind::Local(_)
        )
        || argument.origin.primary() != value.origin.primary()
        || !class_source_origin_belongs_to_method(argument.origin.primary(), &source.member)
        || argument.origin.derived().len() != value.origin.derived().len().saturating_add(1)
        || &argument.origin.derived()[..value.origin.derived().len()] != value.origin.derived()
    {
        return None;
    }
    let wrapper_anchor = argument.origin.derived().last()?;
    if wrapper_anchor.bci() != key.call_bci
        || wrapper_anchor.provenance() != crate::source_map::Provenance::Derived
        || wrapper_anchor.method().is_some()
    {
        return None;
    }
    if value.origin.derived().iter().any(|origin| {
        origin.bci() == key.call_bci
            || !class_source_origin_belongs_to_method(origin, &source.member)
    }) {
        return None;
    }
    Some(value)
}

fn class_source_origin_belongs_to_method(
    origin: &crate::source_map::Origin,
    member: &PhysicalMethodId,
) -> bool {
    origin.method().is_none_or(|method| method == member)
}

fn class_source_descriptor_reference_parameter(
    descriptor: &[u8],
    argument_index: usize,
) -> Option<String> {
    let facts = descriptor_facts(descriptor, DescriptorKind::Method).ok()?;
    match crate::lambda::type_of_component(facts.parameters().get(argument_index)?)? {
        crate::ast::Type::Reference(name) => Some(name),
        _ => None,
    }
}

fn class_source_invoke_ast_expression_anchor_count(expression: &crate::ast::Expr) -> usize {
    let direct = expression.origin.derived().len().saturating_add(1);
    match &expression.kind {
        crate::ast::ExprKind::Not { value }
            if matches!(&value.kind, crate::ast::ExprKind::Local(_)) =>
        {
            direct.saturating_add(value.origin.derived().len().saturating_add(1))
        }
        _ => direct,
    }
}

fn class_source_ast_anchor(
    origin: &crate::source_map::Origin,
    member: &PhysicalMethodId,
) -> ClassSourceAstAnchor {
    let origin = origin.clone().in_body(Some(member));
    ClassSourceAstAnchor {
        bci: origin.bci(),
        method: origin.method().cloned(),
        provenance: origin.provenance(),
    }
}

fn descriptor_parameter_count(descriptor: &[u8]) -> Option<usize> {
    let facts = descriptor_facts(descriptor, DescriptorKind::Method).ok()?;
    Some(facts.parameters().len())
}

/// The parameter types one method descriptor states, in slot order, read by the one descriptor
/// parser of this crate; `None` for a descriptor it cannot read whole.
fn descriptor_parameter_types(descriptor: &[u8]) -> Option<Vec<crate::ast::Type>> {
    if descriptor.first() != Some(&b'(') {
        return None;
    }
    let mut types = Vec::new();
    let mut at = 1;
    while descriptor.get(at).copied() != Some(b')') {
        let (ty, next) = crate::lambda::parse_type(descriptor, at)?;
        types.push(ty);
        at = next;
    }
    Some(types)
}

/// Emits the retained statements of one selected physical class-source method. The supplied
/// indentation is an adapter concern; the AST and physical method identity remain this run's.
pub(crate) fn emit_class_source_method_ast(
    ast: &ClassSourceMethodAst,
    indentation: usize,
    budget: &mut Budget,
) -> Result<String, crate::stop::StopReason> {
    crate::emit::emit_class_source_statements(
        &ast.projection.program.stmts,
        &ast.projection.member,
        ast.projection.source_names(),
        indentation,
        budget,
    )
}

/// The bound arena of a complete private source alternative. Indices remain local to this AST.
pub(crate) fn class_source_declared_types(
    ast: &ClassSourceMethodAst,
) -> Option<&DeclaredGenericTypes> {
    ast.projection
        .complete_code
        .then_some(ast.projection.declared_types.as_deref())
        .flatten()
}

/// A positive binding fact alone does not prove the emitted call consumed its final source
/// declaration. Reuse the ordinary AST walk to require one actually adapted call at this BCI.
pub(crate) fn class_source_declared_call_consumed(
    ast: &ClassSourceMethodAst,
    bci: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    if class_source_declared_types(ast).is_none() {
        return Ok(false);
    }
    charge_class_source_ast(&ast.projection, budget)?;
    let mut matches = 0usize;
    let mut consumed = false;
    for_each_statement_expression(&ast.projection.program.stmts, &mut |expression| {
        if matches!(&expression.kind, ExprKind::Call { .. })
            && expression.origin.primary().bci() == bci
            && expression
                .origin
                .primary()
                .method()
                .is_none_or(|member| member == &ast.projection.member)
        {
            matches += 1;
            consumed = expression.declared_call;
        }
    });
    for_each_statement(&ast.projection.program.stmts, &mut |statement| {
        if matches!(&statement.kind, StmtKind::ConstructorCall { .. })
            && statement.origin.primary().bci() == bci
            && statement
                .origin
                .primary()
                .method()
                .is_none_or(|member| member == &ast.projection.member)
        {
            matches += 1;
            consumed = statement.declared_call;
        }
    });
    crate::stop::poll(budget, Some(bci))?;
    Ok(matches == 1 && consumed)
}

/// A bound field fact alone does not prove that the final typed AST consumed it. Reads must be
/// represented by the exact declared Field expression; writes carry a builder marker only after
/// the typed field-write path succeeds.
pub(crate) fn class_source_declared_field_consumed(
    ast: &ClassSourceMethodAst,
    bci: u32,
    write: bool,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(types) = class_source_declared_types(ast) else {
        return Ok(false);
    };
    charge_class_source_ast(&ast.projection, budget)?;
    let mut facts = 0usize;
    let mut expected_type = None;
    for (_, member) in &types.members {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        if let DeclaredGenericMemberTypes::Field {
            bci: member_bci,
            ty,
            ..
        } = member
            && *member_bci == bci
        {
            facts += 1;
            expected_type = Some(*ty);
        }
    }
    if facts != 1 {
        crate::stop::poll(budget, Some(bci))?;
        return Ok(false);
    }

    let mut matches = 0usize;
    let mut consumed = false;
    if write {
        for_each_statement(&ast.projection.program.stmts, &mut |statement| {
            if matches!(&statement.kind, crate::ast::StmtKind::FieldAssign { .. })
                && statement.origin.primary().bci() == bci
                && statement
                    .origin
                    .primary()
                    .method()
                    .is_none_or(|member| member == &ast.projection.member)
            {
                matches += 1;
                consumed = statement.declared_field;
            }
        });
    } else {
        for_each_statement_expression(&ast.projection.program.stmts, &mut |expression| {
            if matches!(&expression.kind, ExprKind::Field { .. })
                && expression.origin.primary().bci() == bci
                && expression
                    .origin
                    .primary()
                    .method()
                    .is_none_or(|member| member == &ast.projection.member)
            {
                matches += 1;
                consumed = expression.declared_type == expected_type;
            }
        });
    }
    crate::stop::poll(budget, Some(bci))?;
    Ok(matches == 1 && consumed)
}

/// Walks every statement, including nested bodies, without inspecting or changing expressions.
fn for_each_statement<'a>(
    statements: &'a [crate::ast::Stmt],
    visit: &mut dyn FnMut(&'a crate::ast::Stmt),
) {
    use crate::ast::StmtKind;
    for statement in statements {
        visit(statement);
        match &statement.kind {
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => {
                for_each_statement(then_body, visit);
                for_each_statement(else_body, visit);
            }
            StmtKind::While { body, .. } | StmtKind::DoWhile { body, .. } => {
                for_each_statement(body, visit)
            }
            StmtKind::For {
                init, update, body, ..
            } => {
                for_each_statement(std::slice::from_ref(init), visit);
                for_each_statement(std::slice::from_ref(update), visit);
                for_each_statement(body, visit);
            }
            StmtKind::ForEach { body, .. } => for_each_statement(body, visit),
            StmtKind::Switch { arms, .. } => {
                for arm in arms {
                    for_each_statement(&arm.body, visit);
                }
            }
            StmtKind::Try {
                catches,
                body,
                finally_body,
                ..
            } => {
                for catch in catches {
                    for_each_statement(&catch.body, visit);
                }
                for_each_statement(body, visit);
                if let Some(body) = finally_body {
                    for_each_statement(body, visit);
                }
            }
            StmtKind::Synchronized { body, .. } => for_each_statement(body, visit),
            _ => {}
        }
    }
}

fn declared_class_receiver(
    expression: &Expr,
    types: &DeclaredGenericTypes,
    class_name: Option<&str>,
) -> bool {
    matches!(&expression.kind, ExprKind::Local(name) if name == "this")
        || matches!(&expression.kind, ExprKind::Super { .. })
        || matches!(&expression.presented, Some(Type::Reference(name)) if Some(name.as_str()) == class_name)
        || expression.declared_type.is_some_and(|node| {
            let is_class = |node| matches!(types.types.get(node),
                Some(DeclaredGenericType::Reference { declaration, .. })
                    if types.declaration.as_ref().is_some_and(|owner| {
                        declaration.definition == owner.definition && declaration.loader == owner.loader
                    }));
            is_class(node) || types.relations.iter().any(|(from, to)| *from == node && is_class(*to))
        })
}

/// Check the emitted uses of the selected class's scope and receiver. A direct `this` used
/// only to access an exact own field is stable across the two header spellings; its field type
/// and consumers are checked by the field component. Other receiver uses can depend on the
/// substituted parents, including receivers of static methods' bytecode sites.
pub(crate) fn class_source_declared_uses_header(
    ast: &ClassSourceMethodAst,
    class_internal: &[u8],
    own_fields: &[(&[u8], &[u8])],
    field_uses: &[crate::generic_source_proof::SameClassFieldUse],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(types) = class_source_declared_types(ast) else {
        return Ok(true);
    };
    if types.raw_header_fallback {
        return Ok(true);
    }
    let class_name = crate::names::source_class_name(&JvmBytes(class_internal.to_vec()));
    let scope = |node, budget: &mut Budget| {
        crate::generic_types::declared_type_uses_class_header(types, node, budget)
            .map_err(|error| crate::stop::stop_from_error(budget, error, None))
    };
    for node in types
        .parameters
        .iter()
        .map(|(_, node)| *node)
        .chain(types.result)
        .chain(
            types
                .bounds
                .iter()
                .filter(|(variable, _)| types.method_parameters.contains(variable))
                .flat_map(|(_, bounds)| bounds.iter().copied()),
        )
    {
        if scope(node, budget)? {
            return Ok(true);
        }
    }
    if let Some(signature) = types.method_signature.as_ref() {
        charge_class_source_metadata(
            budget,
            signature.throws.len().saturating_mul(
                types
                    .method_parameters
                    .len()
                    .saturating_add(types.class_parameters.len())
                    .saturating_add(1),
            ),
            None,
        )?;
        for ty in &signature.throws {
            if let jarde_reader::signature::SignatureType::TypeVariable(var_name) = ty {
                let shadowed_by_method = types.method_parameters.iter().any(|&node| {
                    matches!(
                        types.types.get(node),
                        Some(DeclaredGenericType::Variable { name, .. }) if name.0 == *var_name
                    )
                });
                if !shadowed_by_method
                    && types.class_parameters.iter().any(|&node| {
                        matches!(
                            types.types.get(node),
                            Some(DeclaredGenericType::Variable { name, .. }) if name.0 == *var_name
                        )
                    })
                {
                    return Ok(true);
                }
            }
        }
    }

    charge_class_source_ast(&ast.projection, budget)?;
    use std::collections::BTreeSet;
    let mut own_field_points = BTreeSet::new();
    for site in field_uses {
        charge_class_source_metadata(budget, own_fields.len().saturating_add(1), Some(site.bci))?;
        if site.physical_method == ast.projection.member
            && site.owner == class_internal
            && own_fields.contains(&(site.name.as_slice(), site.descriptor.as_slice()))
        {
            own_field_points.insert(site.bci);
        }
    }
    // Exempt the receiver occurrence, even when another expression shares its physical BCI.
    let mut own_field_receivers = BTreeSet::new();
    let mut remember_receiver = |receiver: &Expr, bci| {
        if own_field_points.contains(&bci)
            && matches!(&receiver.kind, ExprKind::Local(name) if name == "this")
        {
            own_field_receivers.insert(std::ptr::from_ref(receiver));
        }
    };
    let statements = &ast.projection.program.stmts;
    let mut declared_ctor_depends = Ok(false);
    for_each_statement(statements, &mut |statement| {
        if let StmtKind::FieldAssign {
            receiver: Some(receiver),
            ..
        } = &statement.kind
        {
            remember_receiver(receiver, statement.origin.primary().bci());
        }
        if matches!(declared_ctor_depends, Ok(false))
            && matches!(&statement.kind, StmtKind::ConstructorCall { .. })
            && statement.declared_call
        {
            let bci = statement.origin.primary().bci();
            declared_ctor_depends = (|| {
                charge_class_source_metadata(
                    budget,
                    types
                        .members
                        .len()
                        .saturating_add(types.relations.len())
                        .saturating_add(1),
                    Some(bci),
                )?;
                for (_, member) in &types.members {
                    if let DeclaredGenericMemberTypes::Method {
                        bci: member_bci,
                        application,
                        ..
                    } = member
                        && *member_bci == bci
                    {
                        let inherited = types.receiver.is_some_and(|receiver| {
                            receiver == *application
                                || types.relations.contains(&(receiver, *application))
                        });
                        if inherited
                            && crate::generic_types::has_source_arguments(
                                types,
                                *application,
                                budget,
                            )
                            .map_err(|error| {
                                crate::stop::stop_from_error(budget, error, Some(bci))
                            })?
                        {
                            return Ok(true);
                        }
                        if scope(*application, budget)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            })();
        }
    });
    if declared_ctor_depends? {
        return Ok(true);
    }
    for_each_statement_expression(statements, &mut |expression| {
        if let ExprKind::Field { receiver, .. } = &expression.kind {
            remember_receiver(receiver, expression.origin.primary().bci());
        }
    });
    let mut dependent = Ok(false);
    for_each_statement_expression(statements, &mut |expression| {
        if !matches!(dependent, Ok(false))
            || own_field_receivers.contains(&std::ptr::from_ref(expression))
        {
            return;
        }
        dependent = (|| {
            charge_class_source_metadata(
                budget,
                types.relations.len().saturating_add(1),
                Some(expression.origin.primary().bci()),
            )?;
            if declared_class_receiver(expression, types, class_name.as_deref()) {
                return Ok(true);
            }
            match expression.declared_type {
                Some(node) => scope(node, budget),
                None => Ok(false),
            }
        })();
    });
    dependent
}

/// Check affected inherited consumers against this same typed AST before a class transaction
/// changes its Header. This supplies no publication decision and performs no dependency reads.
pub(crate) fn class_source_declared_header_consumers(
    ast: &ClassSourceMethodAst,
    parent: &crate::source_proof::ReferenceClassHeader,
    class_internal: &[u8],
    parent_internal: &[u8],
    invokes: &[crate::generic_source_proof::SameClassInvokeUse],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    use DeclaredGenericMemberTypes as Member;
    let Some(types) = class_source_declared_types(ast) else {
        return Ok(false);
    };
    let Some(actual) = &types.declaration else {
        return Ok(false);
    };
    if actual.definition != ast.projection.member.owner {
        return Ok(false);
    }
    charge_class_source_ast(&ast.projection, budget)?;
    if ast.projection.member.name.0 == b"<init>" {
        let Some(consumers) = class_source_method_body_consumers(ast, budget)? else {
            return Ok(false);
        };
        let Some(init) = consumers.init_record.as_ref() else {
            return Ok(false);
        };
        if !init.presented
            || !init.declares_raw_class(class_internal)
            || consumers.constructor_calls.len() != 1
        {
            return Ok(false);
        }
        let prologue = &consumers.constructor_calls[0];
        let expected_owner = match prologue.target {
            crate::ast::ConstructorTarget::Super => parent_internal,
            crate::ast::ConstructorTarget::This => class_internal,
        };
        if Some(prologue.bci) != init.bci
            || init.target != Some(prologue.target)
            || !init
                .class
                .as_ref()
                .is_some_and(|name| JvmBytes::from_unicode(name).0 == expected_owner)
            || !prologue.catch_scopes.is_empty()
        {
            return Ok(false);
        }
        charge_class_source_metadata(
            budget,
            invokes.len().saturating_add(parent.methods.len()),
            Some(prologue.bci),
        )?;
        let Some(prologue_invoke) = invokes.iter().find(|invoke| {
            invoke.physical_caller == ast.projection.member
                && invoke.bci == prologue.bci
                && invoke.opcode == 0xb7
                && invoke.owner == expected_owner
                && invoke.name == b"<init>"
                && invoke.constructor_receiver
                    == Some(
                        crate::generic_source_proof::SameClassConstructorReceiver::UninitializedThis,
                    )
        }) else {
            return Ok(false);
        };
        let bare_super_ok = prologue.target == crate::ast::ConstructorTarget::Super
            && prologue.arguments.is_empty()
            && prologue_invoke.descriptor == b"()V"
            && {
                let mut constructors = parent.methods.iter().enumerate().filter(|(_, member)| {
                    member.name.raw().0 == b"<init>" && member.descriptor.raw().0 == b"()V"
                });
                match (constructors.next(), constructors.next()) {
                    (Some((position, constructor)), None) => {
                        let accessible =
                            constructor.access_flags & (crate::facts::ACC_PUBLIC | 0x0004) != 0
                                || (constructor.access_flags & crate::facts::ACC_PRIVATE == 0
                                    && actual.loader == parent.loader
                                    && crate::source_proof::internal_package(class_internal)
                                        == crate::source_proof::internal_package(parent_internal));
                        accessible
                            && parent
                                .generic_signatures
                                .as_ref()
                                .and_then(|signatures| signatures.methods.get(position))
                                .is_some_and(Option::is_none)
                    }
                    _ => false,
                }
            };
        let bound_declared_ctor_ok = if bare_super_ok {
            true
        } else {
            charge_class_source_metadata(
                budget,
                types
                    .members
                    .len()
                    .saturating_add(types.unique_calls.len())
                    .saturating_add(1),
                Some(prologue.bci),
            )?;
            let mut matching_members = types.members.iter().filter(|(_, member)| {
                matches!(
                    member,
                    Member::Method { bci, declaration, .. }
                        if *bci == prologue.bci
                            && matches!(
                                &declaration.member,
                                jarde_reader::model::SymbolRef::Method {
                                    owner,
                                    name,
                                    descriptor,
                                } if owner.0 == expected_owner
                                    && name.0 == b"<init>"
                                    && descriptor.0 == prologue_invoke.descriptor
                            )
                )
            });
            if let (
                Some((
                    block,
                    Member::Method {
                        application,
                        parameters,
                        result,
                        ..
                    },
                )),
                None,
            ) = (matching_members.next(), matching_members.next())
            {
                let uniquely_bound = types
                    .unique_calls
                    .iter()
                    .any(|call| call.bci == prologue.bci && &call.block == block);
                let needs_declared = crate::generic_types::method_has_source_arguments(
                    types,
                    *application,
                    parameters,
                    *result,
                    budget,
                )
                .map_err(|error| crate::stop::stop_from_error(budget, error, Some(prologue.bci)))?;
                uniquely_bound
                    && (!needs_declared
                        || class_source_declared_call_consumed(ast, prologue.bci, budget)?)
            } else {
                false
            }
        };
        if !bound_declared_ctor_ok {
            return Ok(false);
        }
    }
    for (_, member) in &types.members {
        let (bci, application, field) = match member {
            Member::Field {
                bci, application, ..
            } => (*bci, *application, true),
            Member::Method {
                bci, application, ..
            } => (*bci, *application, false),
        };
        charge_class_source_metadata(budget, types.relations.len().saturating_add(1), Some(bci))?;
        let inherited = types.receiver.is_some_and(|receiver| {
            receiver == application || types.relations.contains(&(receiver, application))
        });
        if !inherited
            || !crate::generic_types::has_source_arguments(types, application, budget)
                .map_err(|error| crate::stop::stop_from_error(budget, error, Some(bci)))?
        {
            continue;
        }
        let consumed = if field {
            let Some(opcode @ 0xb2..=0xb5) = class_source_instruction_opcode(ast, bci, budget)?
            else {
                return Ok(false);
            };
            class_source_declared_field_consumed(ast, bci, matches!(opcode, 0xb3 | 0xb5), budget)?
        } else {
            class_source_declared_call_consumed(ast, bci, budget)?
        };
        if !consumed {
            return Ok(false);
        }
    }
    let class_name = crate::names::source_class_name(&JvmBytes(class_internal.to_vec()));
    let mut class_invocations = std::collections::BTreeSet::new();
    let mut walked = Ok(());
    for_each_statement_expression(&ast.projection.program.stmts, &mut |expression| {
        if let ExprKind::Call {
            receiver: Some(receiver),
            ..
        } = &expression.kind
            && walked.is_ok()
        {
            let bci = expression.origin.primary().bci();
            walked = charge_class_source_metadata(
                budget,
                types.relations.len().saturating_add(1),
                Some(bci),
            );
            if walked.is_ok() && declared_class_receiver(receiver, types, class_name.as_deref()) {
                class_invocations.insert(bci);
            }
        }
    });
    walked?;
    for invoke in invokes {
        charge_class_source_metadata(
            budget,
            types.members.len().saturating_add(1),
            Some(invoke.bci),
        )?;
        if invoke.name == b"<init>" || invoke.opcode == 0xb8 {
            continue;
        }
        if !class_invocations.contains(&invoke.bci)
            && !invoke.receiver_value_fact.as_ref().is_some_and(|fact| {
                types.receiver.is_some()
                    && matches!(
                        fact.definition,
                        jarde_jvm::method_ir::Definition::Entry {
                            slot: jarde_jvm::method_ir::Slot::Local(0),
                            ..
                        }
                    )
            })
        {
            continue;
        }
        let Some((block, Member::Method { application, .. })) = types
            .members
            .iter()
            .find(|(_, member)| matches!(member, Member::Method { bci, .. } if *bci == invoke.bci))
        else {
            return Ok(false);
        };
        if crate::generic_types::has_source_arguments(types, *application, budget)
            .map_err(|error| crate::stop::stop_from_error(budget, error, Some(invoke.bci)))?
            && (!types
                .unique_calls
                .iter()
                .any(|call| call.bci == invoke.bci && &call.block == block)
                || !class_source_declared_call_consumed(ast, invoke.bci, budget)?)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The same guard as [`class_source_declared_header_consumers`], for the inherited field
/// accesses of this same typed AST. A `getfield`/`putfield` on `this` that names an inherited
/// owner must stay bound to its declared member and be consumed by the typed source write or
/// read; an unbound access would silently fall back to the erased spelling once the Header
/// transaction parameterizes the parent, so it refuses.
pub(crate) fn class_source_declared_header_field_consumers(
    ast: &ClassSourceMethodAst,
    own_fields: &[(&[u8], &[u8])],
    field_uses: &[crate::generic_source_proof::SameClassFieldUse],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    use DeclaredGenericMemberTypes as Member;
    let Some(types) = class_source_declared_types(ast) else {
        return Ok(false);
    };
    let Some(actual) = &types.declaration else {
        return Ok(false);
    };
    if actual.definition != ast.projection.member.owner {
        return Ok(false);
    }
    let jarde_reader::model::SymbolRef::Method {
        owner: class_internal,
        ..
    } = &actual.member
    else {
        return Ok(false);
    };
    charge_class_source_ast(&ast.projection, budget)?;
    let class_name = crate::names::source_class_name(class_internal);
    let mut class_fields = std::collections::BTreeSet::new();
    let mut walked = Ok(());
    let mut record_receiver = |receiver: &Expr, bci| {
        if walked.is_ok() {
            walked = charge_class_source_metadata(
                budget,
                types.relations.len().saturating_add(1),
                Some(bci),
            );
            if walked.is_ok() && declared_class_receiver(receiver, types, class_name.as_deref()) {
                class_fields.insert(bci);
            }
        }
    };
    let statements = &ast.projection.program.stmts;
    for_each_statement(statements, &mut |statement| {
        if let StmtKind::FieldAssign {
            receiver: Some(receiver),
            ..
        } = &statement.kind
        {
            record_receiver(receiver, statement.origin.primary().bci());
        }
    });
    for_each_statement_expression(statements, &mut |expression| {
        if let ExprKind::Field { receiver, .. } = &expression.kind {
            record_receiver(receiver, expression.origin.primary().bci());
        }
    });
    walked?;
    for use_site in field_uses {
        let own_declared_field = use_site.owner.as_slice() == class_internal.0
            && own_fields.iter().any(|(name, descriptor)| {
                *name == use_site.name.as_slice() && *descriptor == use_site.descriptor.as_slice()
            });
        if use_site.physical_method != ast.projection.member
            || !matches!(use_site.opcode, 0xb4 | 0xb5)
            || own_declared_field
            || !(class_fields.contains(&use_site.bci)
                || matches!(
                    use_site.receiver_source,
                    Some(crate::generic_source_proof::SameClassFieldReceiverSource::This)
                ))
        {
            continue;
        }
        charge_class_source_metadata(
            budget,
            types.members.len().saturating_add(1),
            Some(use_site.bci),
        )?;
        if !types
            .members
            .iter()
            .any(|(_, member)| matches!(member, Member::Field { bci, .. } if *bci == use_site.bci))
        {
            return Ok(false);
        }
        if !class_source_declared_field_consumed(
            ast,
            use_site.bci,
            use_site.opcode == 0xb5,
            budget,
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod declared_header_field_consumers_tests {
    use super::*;
    use crate::ast::{Stmt, StmtKind};
    use jarde_jvm::resolver::ResolvedMemberRef;
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalVariant, SnapshotId, SymbolRef,
    };
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 18,
            analysis_steps: 1 << 18,
            output_bytes: 1 << 20,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        }
    }

    fn definition(name: &str) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId(name.to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest(name.to_owned()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        }
    }

    /// `BoxChild.run()V` staged for the declared-type domain with the supplied types.
    fn ast(declared_types: DeclaredGenericTypes) -> ClassSourceMethodAst {
        let owner = definition("child");
        let member = PhysicalMethodId {
            owner: owner.clone(),
            name: JvmBytes(b"run".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        let source = ClassSourceMethodAstSource {
            program: build::Program {
                stmts: vec![Stmt::new(
                    StmtKind::Return { value: None },
                    OriginSet::new(crate::source_map::Origin::direct(7)),
                )],
                field_increments: BTreeMap::new(),
                statements: 1,
                ragged: false,
                lambdas: Vec::new(),
                accessors: Vec::new(),
                accessor_refusals: Vec::new(),
                array_constructor_sites: Vec::new(),
                lambda_refusals: Vec::new(),
                lambdas_presented: 0,
                accessors_presented: 0,
            },
            declared_types: Some(Arc::new(declared_types)),
            declared_types_cause: None,
            member,
            declaring_class: None,
            parameter_names: Vec::new(),
            parameter_slots: Vec::new(),
            complete_code: true,
            has_exception_handlers: false,
            instruction_count: 8,
            instruction_bcis: (0..8).collect(),
            instruction_opcodes: (0..8).map(|bci| (bci, 0)).collect(),
            call_targets: Vec::new(),
            anonymous_constructor_initializer_bci: None,
            generic_call_init: None,
            instance_field_write_evidence: None,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        };
        ClassSourceMethodAst {
            projection: Arc::new(source),
        }
    }

    /// `BoxChild`'s own bound declaration; its member set stays empty, so every inherited
    /// access is unbound and every own-class access is out of scope for this check.
    fn child_types() -> DeclaredGenericTypes {
        DeclaredGenericTypes {
            declaration: Some(ResolvedMemberRef {
                loader: LoaderId("test-loader".to_owned()),
                definition: definition("child"),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"sample/BoxChild".to_vec()),
                    name: JvmBytes(b"run".to_vec()),
                    descriptor: JvmBytes(b"()V".to_vec()),
                },
            }),
            ..Default::default()
        }
    }

    fn field_use(
        member: &PhysicalMethodId,
        bci: u32,
        opcode: u8,
        owner: &[u8],
        receiver: Option<crate::generic_source_proof::SameClassFieldReceiverSource>,
    ) -> crate::generic_source_proof::SameClassFieldUse {
        crate::generic_source_proof::SameClassFieldUse {
            caller: "run".to_owned(),
            physical_method: member.clone(),
            bci,
            opcode,
            owner: owner.to_vec(),
            name: b"tag".to_vec(),
            descriptor: b"Ljava/lang/Object;".to_vec(),
            read_expressible: None,
            write_source: None,
            receiver_source: receiver,
            source_complete: true,
        }
    }

    #[test]
    fn refuses_unbound_this_receiver_inherited_field_access() {
        let ast = ast(child_types());
        let mut budget = Budget::new(limits());
        let member = ast.projection.member.clone();
        let uses = [field_use(
            &member,
            6,
            0xb5,
            b"sample/BoxParent",
            Some(crate::generic_source_proof::SameClassFieldReceiverSource::This),
        )];
        assert!(matches!(
            class_source_declared_header_field_consumers(&ast, &[], &uses, &mut budget),
            Ok(false)
        ));
        // An inherited field accessed through the subclass's own symbolic owner (`this.tag`) is
        // still inherited when the subclass declares no matching physical field.
        let subclass_symbolic = [field_use(
            &member,
            6,
            0xb4,
            b"sample/BoxChild",
            Some(crate::generic_source_proof::SameClassFieldReceiverSource::This),
        )];
        assert!(matches!(
            class_source_declared_header_field_consumers(
                &ast,
                &[],
                &subclass_symbolic,
                &mut budget
            ),
            Ok(false)
        ));
    }

    #[test]
    fn skips_own_fields_and_non_this_receivers() {
        let ast = ast(child_types());
        let mut budget = Budget::new(limits());
        let member = ast.projection.member.clone();
        let own_fields: &[(&[u8], &[u8])] = &[(b"tag", b"Ljava/lang/Object;")];
        let uses = [
            field_use(
                &member,
                2,
                0xb5,
                b"sample/BoxChild",
                Some(crate::generic_source_proof::SameClassFieldReceiverSource::This),
            ),
            field_use(
                &member,
                6,
                0xb4,
                b"sample/BoxParent",
                Some(
                    crate::generic_source_proof::SameClassFieldReceiverSource::Parameter {
                        slot: 1,
                    },
                ),
            ),
        ];
        assert!(matches!(
            class_source_declared_header_field_consumers(&ast, own_fields, &uses, &mut budget),
            Ok(true)
        ));
    }

    #[test]
    fn refuses_without_a_bound_declaration() {
        let ast = ast(DeclaredGenericTypes::default());
        let mut budget = Budget::new(limits());
        let member = ast.projection.member.clone();
        let uses = [field_use(&member, 6, 0xb4, b"sample/BoxParent", None)];
        assert!(matches!(
            class_source_declared_header_field_consumers(&ast, &[], &uses, &mut budget),
            Ok(false)
        ));
    }
}

/// Re-emit a retained program through the ordinary artifact writer and its exact replay. The
/// owning class adapter supplies the same physical declaration facts; no new recovery is run.
pub(crate) fn emit_class_source_method_artifact(
    ast: &ClassSourceMethodAst,
    access_flags: u16,
    profile: SourceTarget,
    budget: &mut Budget,
) -> Result<(String, SourceMap), StopReason> {
    let source = &ast.projection;
    let parameter_slots = descriptor_facts(&source.member.descriptor.0, DescriptorKind::Method)
        .ok()
        .and_then(|descriptor| descriptor.parameter_slots())
        .ok_or(StopReason::Interrupted {
            code: "jre_class_source_ast_descriptor",
            at: None,
        })?
        + u16::from(access_flags & crate::facts::ACC_STATIC == 0);
    let mut method = crate::MethodFacts::from_raw(
        source.member.name.clone(),
        source.member.descriptor.clone(),
        parameter_slots,
    )
    .with_access_flags(access_flags);
    if let Some(declaring) = &source.declaring_class {
        method = method.with_declaring_class(declaring.clone());
    }
    let facts = RecoveryFacts::new(method);
    let declaration = declaration::plan(facts.method(), profile);
    let emitted = emit_for_projection(
        &source.program.stmts,
        &facts,
        declaration.declaration(),
        Some(&source.member),
        &[],
        source.declared_types_cause,
        budget,
    )?;
    let mut phase = EvidencePhase::new();
    let (map, materialized) = emit_source_map(
        &source.program.stmts,
        &facts,
        declaration.declaration(),
        Some(&source.member),
        SegmentPublication::Whole,
        &emitted,
        source.declared_types_cause,
        &mut phase,
        budget,
    )?;
    if materialized != Materialized::Complete {
        return Err(phase.reason());
    }
    Ok((emitted.text, map))
}

/// One direct-super constructor's same-run contiguous primitive-array write prefix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInstanceArrayConstructorProjection {
    pub member: PhysicalMethodId,
    pub writes: Vec<ClassSourceInstanceArrayFieldWrite>,
}

/// Field identity and BCI only; its RHS remains in the retained physical AST.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInstanceArrayFieldWrite {
    pub bci: u32,
    pub owner: JvmBytes,
    pub name: JvmBytes,
    pub descriptor: JvmBytes,
    pub element: Type,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceInstanceArrayCall {
    pub target: crate::facts::CallTarget,
    pub presented: Option<Type>,
    pub arguments: Vec<Option<Type>>,
}

pub(crate) fn class_source_instance_array_constructor_projection(
    ast: &ClassSourceMethodAst,
    budget: &mut Budget,
) -> Result<Option<ClassSourceInstanceArrayConstructorProjection>, crate::stop::StopReason> {
    let source = &ast.projection;
    let Some(init) = source.generic_call_init.as_ref() else {
        return Ok(None);
    };
    let first_is_super = source.program.stmts.first().is_some_and(|stmt| {
        matches!(
            &stmt.kind,
            StmtKind::ConstructorCall {
                target: ConstructorTarget::Super,
                ..
            }
        ) && Some(stmt.origin.primary().bci()) == init.bci
    });
    if !source.complete_code
        || source.has_exception_handlers
        || !init.presented
        || init.target != Some(ConstructorTarget::Super)
        || !first_is_super
    {
        return Ok(None);
    }
    let Some(inventory) = source.instance_field_write_evidence.as_ref() else {
        return Ok(None);
    };
    let map_items = u64::try_from(inventory.len())
        .unwrap_or(u64::MAX)
        .saturating_mul(2);
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        map_items,
        source.instruction_bcis.first().copied(),
    )?;
    let mut by_bci = std::collections::HashMap::with_capacity(inventory.len());
    let mut by_field = std::collections::HashMap::<(&[u8], &[u8], &[u8]), Vec<u32>>::with_capacity(
        inventory.len(),
    );
    for write in inventory {
        crate::stop::poll(budget, Some(write.bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(write.bci),
        )?;
        if by_bci.insert(write.bci, write).is_some() {
            return Ok(None);
        }
        by_field
            .entry((
                write.owner.0.as_slice(),
                write.name.0.as_slice(),
                write.descriptor.0.as_slice(),
            ))
            .or_default()
            .push(write.bci);
    }
    let mut writes = Vec::new();
    for stmt in source.program.stmts.iter().skip(1) {
        let bci = stmt.origin.primary().bci();
        crate::stop::poll(budget, Some(bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        let StmtKind::FieldAssign {
            receiver: Some(receiver),
            name,
            op: AssignOp::Assign,
            value,
        } = &stmt.kind
        else {
            break;
        };
        if !matches!(&receiver.kind,ExprKind::Local(name) if name=="this")
            || !primitive_array_initializer(value, budget)?
        {
            break;
        }
        let ExprKind::NewArray { element, .. } = &value.kind else {
            break;
        };
        let Some(evidence) = by_bci.get(&bci).copied() else {
            break;
        };
        if evidence.is_static || evidence.name != JvmBytes::from_unicode(name) {
            break;
        }
        let key = (
            evidence.owner.0.as_slice(),
            evidence.name.0.as_slice(),
            evidence.descriptor.0.as_slice(),
        );
        let Some(all) = by_field.get(&key) else {
            return Ok(None);
        };
        if all.len() != 1 || all[0] != bci {
            return Ok(None);
        }
        let fact_cost = evidence
            .owner
            .0
            .len()
            .saturating_add(evidence.name.0.len())
            .saturating_add(evidence.descriptor.0.len())
            .saturating_add(1);
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(fact_cost).unwrap_or(u64::MAX),
            Some(bci),
        )?;
        writes.push(ClassSourceInstanceArrayFieldWrite {
            bci,
            owner: evidence.owner.clone(),
            name: evidence.name.clone(),
            descriptor: evidence.descriptor.clone(),
            element: element.clone(),
        });
    }
    Ok(
        (!writes.is_empty()).then_some(ClassSourceInstanceArrayConstructorProjection {
            member: source.member.clone(),
            writes,
        }),
    )
}

fn primitive_array_initializer(
    expr: &Expr,
    budget: &mut Budget,
) -> Result<bool, crate::stop::StopReason> {
    crate::stop::poll(budget, Some(expr.origin.primary().bci()))?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        1,
        Some(expr.origin.primary().bci()),
    )?;
    let ExprKind::NewArray {
        element,
        lengths,
        initializers: Some(values),
        total_dimensions: 1,
    } = &expr.kind
    else {
        return Ok(false);
    };
    if !lengths.is_empty()
        || !matches!(
            element,
            Type::Boolean
                | Type::Byte
                | Type::Char
                | Type::Short
                | Type::Int
                | Type::Long
                | Type::Float
                | Type::Double
        )
        || expr.presented.as_ref() != Some(&Type::Reference(format!("{}[]", element.spell())))
    {
        return Ok(false);
    }
    for value in values {
        if !primitive_array_value(value, budget)? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn primitive_array_value(
    expr: &Expr,
    budget: &mut Budget,
) -> Result<bool, crate::stop::StopReason> {
    let mut current = expr;
    loop {
        crate::stop::poll(budget, Some(current.origin.primary().bci()))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(current.origin.primary().bci()),
        )?;
        match &current.kind {
            ExprKind::Integer(_)
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_) => return Ok(true),
            ExprKind::Cast {
                ty:
                    Type::Boolean
                    | Type::Byte
                    | Type::Char
                    | Type::Short
                    | Type::Int
                    | Type::Long
                    | Type::Float
                    | Type::Double,
                value,
                source_type_name: None,
            } => current = value,
            ExprKind::Call {
                receiver: None,
                args,
                ..
            } => {
                for arg in args {
                    if !primitive_array_literal(arg, budget)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            _ => return Ok(false),
        }
    }
}

fn primitive_array_literal(
    expr: &Expr,
    budget: &mut Budget,
) -> Result<bool, crate::stop::StopReason> {
    let mut current = expr;
    loop {
        crate::stop::poll(budget, Some(current.origin.primary().bci()))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(current.origin.primary().bci()),
        )?;
        match &current.kind {
            ExprKind::Integer(_)
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_) => return Ok(true),
            ExprKind::Cast {
                ty:
                    Type::Boolean
                    | Type::Byte
                    | Type::Char
                    | Type::Short
                    | Type::Int
                    | Type::Long
                    | Type::Float
                    | Type::Double,
                value,
                source_type_name: None,
            } => current = value,
            _ => return Ok(false),
        }
    }
}

fn field_write_value<'a>(
    ast: &'a ClassSourceMethodAst,
    bci: u32,
    budget: &mut Budget,
) -> Result<Option<&'a Expr>, crate::stop::StopReason> {
    for stmt in &ast.projection.program.stmts {
        crate::stop::poll(budget, Some(stmt.origin.primary().bci()))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(stmt.origin.primary().bci()),
        )?;
        if stmt.origin.primary().bci() == bci {
            return Ok(match &stmt.kind {
                StmtKind::FieldAssign { value, .. } => Some(value),
                _ => None,
            });
        }
    }
    Ok(None)
}

pub(crate) fn class_source_instance_array_rhs_equal(
    a: &ClassSourceMethodAst,
    ab: u32,
    b: &ClassSourceMethodAst,
    bb: u32,
    budget: &mut Budget,
) -> Result<bool, crate::stop::StopReason> {
    let (Some(left), Some(right)) = (
        field_write_value(a, ab, budget)?,
        field_write_value(b, bb, budget)?,
    ) else {
        return Ok(false);
    };
    compare_array_expr(left, &a.projection, right, &b.projection, budget)
}

fn compare_array_expr(
    a: &Expr,
    asrc: &ClassSourceMethodAstSource,
    b: &Expr,
    bsrc: &ClassSourceMethodAstSource,
    budget: &mut Budget,
) -> Result<bool, crate::stop::StopReason> {
    crate::stop::poll(budget, Some(a.origin.primary().bci()))?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        1,
        Some(a.origin.primary().bci()),
    )?;
    if a.presented != b.presented {
        return Ok(false);
    }
    let (
        ExprKind::NewArray {
            element: ae,
            lengths: al,
            initializers: Some(av),
            total_dimensions: ad,
        },
        ExprKind::NewArray {
            element: be,
            lengths: bl,
            initializers: Some(bv),
            total_dimensions: bd,
        },
    ) = (&a.kind, &b.kind)
    else {
        return Ok(false);
    };
    if ae != be || ad != bd || !al.is_empty() || !bl.is_empty() || av.len() != bv.len() {
        return Ok(false);
    }
    for (x, y) in av.iter().zip(bv) {
        if !compare_array_value(x, asrc, y, bsrc, budget)? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn compare_array_value(
    a: &Expr,
    asrc: &ClassSourceMethodAstSource,
    b: &Expr,
    bsrc: &ClassSourceMethodAstSource,
    budget: &mut Budget,
) -> Result<bool, crate::stop::StopReason> {
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(a.origin.primary().bci()),
    )?;
    let mut pending = vec![(a, b)];
    while let Some((left, right)) = pending.pop() {
        crate::stop::poll(budget, Some(left.origin.primary().bci()))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(left.origin.primary().bci()),
        )?;
        if left.presented != right.presented {
            return Ok(false);
        }
        match (&left.kind, &right.kind) {
            (ExprKind::Integer(x), ExprKind::Integer(y)) if x == y => {}
            (ExprKind::Boolean(x), ExprKind::Boolean(y)) if x == y => {}
            (ExprKind::Long(x), ExprKind::Long(y)) if x == y => {}
            (ExprKind::Float(x), ExprKind::Float(y)) if x == y => {}
            (ExprKind::Double(x), ExprKind::Double(y)) if x == y => {}
            (
                ExprKind::Cast {
                    ty: x,
                    value: xv,
                    source_type_name: xs,
                },
                ExprKind::Cast {
                    ty: y,
                    value: yv,
                    source_type_name: ys,
                },
            ) if x == y && xs == ys => {
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(left.origin.primary().bci()),
                )?;
                pending.push((xv, yv));
            }
            (
                ExprKind::Call {
                    receiver: None,
                    name: x,
                    args: xa,
                },
                ExprKind::Call {
                    receiver: None,
                    name: y,
                    args: ya,
                },
            ) => {
                let xt = array_call_target(asrc, left.origin.primary().bci(), x, budget)?;
                let yt = array_call_target(bsrc, right.origin.primary().bci(), y, budget)?;
                if x != y || xt.is_none() || xt != yt || xa.len() != ya.len() {
                    return Ok(false);
                }
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    u64::try_from(xa.len()).unwrap_or(u64::MAX),
                    Some(left.origin.primary().bci()),
                )?;
                for (xarg, yarg) in xa.iter().zip(ya) {
                    pending.push((xarg, yarg));
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn array_call_target(
    source: &ClassSourceMethodAstSource,
    bci: u32,
    name: &str,
    budget: &mut Budget,
) -> Result<Option<crate::facts::CallTarget>, crate::stop::StopReason> {
    let mut found = None;
    for (site, opcode, target) in &source.call_targets {
        crate::stop::poll(budget, Some(*site))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(*site),
        )?;
        if *site == bci && *opcode == 0xb8 && target.name() == name {
            if found.is_some() {
                return Ok(None);
            }
            let fact_cost = target
                .owner()
                .len()
                .saturating_add(target.name().len())
                .saturating_add(target.descriptor().len())
                .saturating_add(1);
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                u64::try_from(fact_cost).unwrap_or(u64::MAX),
                Some(*site),
            )?;
            found = Some(target.clone());
        }
    }
    Ok(found)
}

pub(crate) fn class_source_instance_array_calls(
    ast: &ClassSourceMethodAst,
    bci: u32,
    budget: &mut Budget,
) -> Result<Option<Vec<ClassSourceInstanceArrayCall>>, crate::stop::StopReason> {
    let Some(value) = field_write_value(ast, bci, budget)? else {
        return Ok(None);
    };
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(bci),
    )?;
    let mut pending = vec![value];
    let mut calls = Vec::new();
    while let Some(expr) = pending.pop() {
        crate::stop::poll(budget, Some(expr.origin.primary().bci()))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(expr.origin.primary().bci()),
        )?;
        match &expr.kind {
            ExprKind::Call {
                receiver: None,
                name,
                args,
            } => {
                let Some(target) =
                    array_call_target(&ast.projection, expr.origin.primary().bci(), name, budget)?
                else {
                    return Ok(None);
                };
                let fact_cost = target
                    .owner()
                    .len()
                    .saturating_add(target.name().len())
                    .saturating_add(target.descriptor().len())
                    .saturating_add(args.len())
                    .saturating_add(1);
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    u64::try_from(fact_cost).unwrap_or(u64::MAX),
                    Some(expr.origin.primary().bci()),
                )?;
                calls.push(ClassSourceInstanceArrayCall {
                    target,
                    presented: expr.presented.clone(),
                    arguments: args
                        .iter()
                        .map(|argument| argument.presented.clone())
                        .collect(),
                });
                pending.extend(args.iter());
            }
            ExprKind::Cast { value, .. } => {
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(expr.origin.primary().bci()),
                )?;
                pending.push(value);
            }
            ExprKind::NewArray {
                initializers: Some(values),
                ..
            } => {
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    u64::try_from(values.len()).unwrap_or(u64::MAX),
                    Some(expr.origin.primary().bci()),
                )?;
                pending.extend(values.iter());
            }
            _ => {}
        }
    }
    Ok(Some(calls))
}

pub(crate) fn emit_class_source_instance_array_initializer(
    ast: &ClassSourceMethodAst,
    bci: u32,
    budget: &mut Budget,
) -> Result<Option<String>, crate::stop::StopReason> {
    let Some(value) = field_write_value(ast, bci, budget)? else {
        return Ok(None);
    };
    Ok(Some(emit_class_initializer_value(
        value,
        &ast.projection.member,
        ast.projection.source_names(),
        budget,
    )?))
}

pub(crate) fn emit_class_source_instance_array_constructor_body(
    ast: &ClassSourceMethodAst,
    removed_bcis: &[u32],
    budget: &mut Budget,
) -> Result<String, crate::stop::StopReason> {
    let first_bci = ast.projection.instruction_bcis.first().copied();
    crate::stop::poll(budget, first_bci)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        program_node_count(&ast.projection.program),
        first_bci,
    )?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(removed_bcis.len()).unwrap_or(u64::MAX),
        first_bci,
    )?;
    let mut removed = std::collections::BTreeSet::new();
    for bci in removed_bcis {
        crate::stop::poll(budget, Some(*bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(*bci),
        )?;
        removed.insert(*bci);
    }
    let mut stmts = Vec::new();
    for stmt in &ast.projection.program.stmts {
        let bci = stmt.origin.primary().bci();
        crate::stop::poll(budget, Some(bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        if !removed.contains(&bci) {
            stmts.push(stmt.clone())
        }
    }
    crate::emit::emit_class_source_statements(
        &stmts,
        &ast.projection.member,
        ast.projection.source_names(),
        1,
        budget,
    )
}

#[cfg(test)]
mod instance_array_prefix_tests {
    use super::*;
    use crate::ast::{Expr, ExprKind, Stmt, StmtKind};
    use jarde_reader::{
        budget::{Budget, Limits},
        model::{
            ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
            PhysicalVariant, SnapshotId,
        },
    };
    use std::collections::BTreeMap;

    fn ast(
        value: Expr,
        target: ConstructorTarget,
        handlers: bool,
        evidence: Option<Vec<crate::field::Evidence>>,
    ) -> ClassSourceMethodAst {
        let owner = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId("instance-array-test".into()),
            },
            class_bytes: ClassBytesId {
                digest: Digest("instance-array-test".into()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        };
        let member = PhysicalMethodId {
            owner,
            name: JvmBytes(b"<init>".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        let call_origin = OriginSet::new(crate::source_map::Origin::direct(0));
        let assign_origin = OriginSet::new(crate::source_map::Origin::direct(2));
        let receiver = Expr::direct(ExprKind::Local("this".into()), 2)
            .presenting(Type::Reference("sample.ArrayFieldStore".into()));
        let mut stmts = vec![
            Stmt::new(
                StmtKind::ConstructorCall {
                    target,
                    args: vec![Expr::direct(ExprKind::Integer(7), 0)],
                },
                call_origin,
            ),
            Stmt::new(
                StmtKind::FieldAssign {
                    receiver: Some(receiver),
                    name: "bytes".into(),
                    op: AssignOp::Assign,
                    value,
                },
                assign_origin,
            ),
        ];
        stmts.push(Stmt::new(
            StmtKind::Return { value: None },
            OriginSet::new(crate::source_map::Origin::direct(7)),
        ));
        let source = ClassSourceMethodAstSource {
            program: build::Program {
                stmts,
                field_increments: BTreeMap::new(),
                statements: 3,
                ragged: false,
                lambdas: Vec::new(),
                accessors: Vec::new(),
                array_constructor_sites: Vec::new(),
                lambda_refusals: Vec::new(),
                accessor_refusals: Vec::new(),
                lambdas_presented: 0,
                accessors_presented: 0,
            },
            declared_types: None,
            declared_types_cause: None,
            member,
            declaring_class: Some(crate::facts::DeclaringClass::new(
                "sample.ArrayFieldStore".replace('.', "/"),
                0x20,
            )),
            parameter_names: Vec::new(),
            parameter_slots: Vec::new(),
            complete_code: true,
            has_exception_handlers: handlers,
            instruction_count: 8,
            instruction_bcis: (0..8).collect(),
            instruction_opcodes: (0..8).map(|bci| (bci, 0)).collect(),
            call_targets: Vec::new(),
            anonymous_constructor_initializer_bci: None,
            generic_call_init: Some(crate::init::InitRecord {
                bci: Some(0),
                target: Some(target),
                class: Some("java/lang/Object".into()),
                declared: Some("sample/ArrayFieldStore".into()),
                presented: true,
                refusal: None,
            }),
            instance_field_write_evidence: evidence,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        };
        ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        }
    }

    fn byte_array(value: i64) -> Expr {
        Expr::direct(
            ExprKind::NewArray {
                element: Type::Byte,
                lengths: Vec::new(),
                initializers: Some(vec![
                    Expr::direct(ExprKind::Integer(value), 3).presenting(Type::Byte),
                ]),
                total_dimensions: 1,
            },
            2,
        )
        .presenting(Type::Reference("byte[]".into()))
    }
    fn evidence() -> Vec<crate::field::Evidence> {
        vec![crate::field::Evidence {
            bci: 2,
            access: crate::facts::FieldAccess::Write,
            is_static: false,
            owner: jarde_reader::model::JvmBytes::from_unicode("sample/ArrayFieldStore"),
            name: jarde_reader::model::JvmBytes::from_unicode("bytes"),
            descriptor: jarde_reader::model::JvmBytes::from_unicode("[B"),
        }]
    }
    fn budget() -> Budget {
        Budget::new(Limits {
            ir_items: 1000,
            analysis_steps: 1000,
            output_bytes: 1000,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }
    fn call_array(argument: i64, descriptor: &str) -> ClassSourceMethodAst {
        let mut ast = ast(
            byte_array(0),
            ConstructorTarget::Super,
            false,
            Some(evidence()),
        );
        let source = std::sync::Arc::get_mut(&mut ast.projection).unwrap();
        let target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Static,
            "sample/ArrayFieldStore",
            "mark",
            descriptor,
            false,
        );
        let arg = Expr::direct(ExprKind::Integer(argument), 4).presenting(Type::Int);
        let call = Expr::direct(
            ExprKind::Call {
                receiver: None,
                name: "mark".into(),
                args: vec![arg],
            },
            3,
        )
        .presenting(Type::Byte);
        let value = Expr::direct(
            ExprKind::NewArray {
                element: Type::Byte,
                lengths: Vec::new(),
                initializers: Some(vec![call]),
                total_dimensions: 1,
            },
            2,
        )
        .presenting(Type::Reference("byte[]".into()));
        let StmtKind::FieldAssign { value: old, .. } = &mut source.program.stmts[1].kind else {
            unreachable!()
        };
        *old = value;
        source.call_targets = vec![(3, 0xb8, target)];
        ast
    }

    #[test]
    fn prefix_emission_keeps_super_arguments_and_final_return() {
        let ast = ast(
            byte_array(10),
            ConstructorTarget::Super,
            false,
            Some(evidence()),
        );
        let mut b = budget();
        let projection = class_source_instance_array_constructor_projection(&ast, &mut b)
            .unwrap()
            .unwrap();
        let body = emit_class_source_instance_array_constructor_body(
            &ast,
            &projection.writes.iter().map(|w| w.bci).collect::<Vec<_>>(),
            &mut b,
        )
        .unwrap();
        assert!(body.contains("super(7);"));
        assert!(body.contains("return;"));
        assert!(!body.contains("this.bytes"));
    }

    #[test]
    fn non_super_handlers_unclaimed_duplicate_and_rhs_mismatch_refuse() {
        for ast in [
            ast(
                byte_array(10),
                ConstructorTarget::This,
                false,
                Some(evidence()),
            ),
            ast(
                byte_array(10),
                ConstructorTarget::Super,
                true,
                Some(evidence()),
            ),
            ast(byte_array(10), ConstructorTarget::Super, false, None),
        ] {
            let mut b = budget();
            assert!(
                class_source_instance_array_constructor_projection(&ast, &mut b)
                    .unwrap()
                    .is_none()
            );
        }
        let mut duplicate = evidence();
        duplicate.extend(evidence());
        let duplicate_ast = ast(
            byte_array(10),
            ConstructorTarget::Super,
            false,
            Some(duplicate),
        );
        let mut b = budget();
        assert!(
            class_source_instance_array_constructor_projection(&duplicate_ast, &mut b)
                .unwrap()
                .is_none()
        );
        let a = ast(
            byte_array(10),
            ConstructorTarget::Super,
            false,
            Some(evidence()),
        );
        let b_ast = ast(
            byte_array(11),
            ConstructorTarget::Super,
            false,
            Some(evidence()),
        );
        let mut b = budget();
        assert!(!class_source_instance_array_rhs_equal(&a, 2, &b_ast, 2, &mut b).unwrap());
    }

    #[test]
    fn static_rhs_call_arguments_and_overload_descriptor_are_exact() {
        let left = call_array(31, "(I)B");
        let other_argument = call_array(32, "(I)B");
        let other_overload = call_array(31, "(J)B");
        let mut b = budget();
        assert!(
            !class_source_instance_array_rhs_equal(&left, 2, &other_argument, 2, &mut b).unwrap()
        );
        assert!(
            !class_source_instance_array_rhs_equal(&left, 2, &other_overload, 2, &mut b).unwrap()
        );
    }

    #[test]
    fn rhs_comparison_preserves_long_and_float_double_raw_bits() {
        let source = ast(
            byte_array(0),
            ConstructorTarget::Super,
            false,
            Some(evidence()),
        );
        let mut b = budget();
        for (left, right) in [
            (
                Expr::direct(ExprKind::Long(1), 1),
                Expr::direct(ExprKind::Long(2), 9),
            ),
            (
                Expr::direct(ExprKind::Float(0x7fc00001), 1),
                Expr::direct(ExprKind::Float(0x7fc00002), 9),
            ),
            (
                Expr::direct(ExprKind::Double(0x7ff8000000000001), 1),
                Expr::direct(ExprKind::Double(0x7ff8000000000002), 9),
            ),
        ] {
            assert!(
                !compare_array_value(
                    &left,
                    &source.projection,
                    &right,
                    &source.projection,
                    &mut b
                )
                .unwrap()
            );
        }
    }

    #[test]
    fn budget_stop_returns_no_candidate() {
        let ast = ast(
            byte_array(10),
            ConstructorTarget::Super,
            false,
            Some(evidence()),
        );
        let mut b = Budget::new(Limits {
            analysis_steps: 0,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            class_source_instance_array_constructor_projection(&ast, &mut b),
            Err(crate::stop::StopReason::Budget { .. })
        ));
    }
}

/// The javac assert-switch field name, for the class-source projection that census-checks it.
pub(crate) const ASSERT_SWITCH_FIELD_NAME: &str = crate::asserts::SWITCH_FIELD_NAME;

/// One member's guard sites folded to `assert` statements, as the class-source projection
/// consumes them: the folded statements, and the `getstatic` BCIs the fold consumed.
pub(crate) type ClassSourceAssertMemberFold = crate::asserts::AssertMemberFold;

/// The proved switch-initialization line of one `<clinit>` body: the class literal its
/// `desiredAssertionStatus()` call reads, the write's BCI, and the statement's position.
pub(crate) type ClassSourceAssertSwitchLine = crate::asserts::AssertSwitchLine;

/// Folds one retained member's javac assert guards into `assert` statements.
///
/// `None` keeps the member verbatim: the body reads the switch field somewhere this fold cannot
/// rewrite. The walk charges the budget per statement and expression node it touches.
pub(crate) fn class_source_assert_member_fold(
    ast: &ClassSourceMethodAst,
    field: &str,
    budget: &mut Budget,
) -> Result<Option<ClassSourceAssertMemberFold>, crate::stop::StopReason> {
    crate::asserts::fold_member_guards(&ast.projection.program.stmts, field, budget)
}

/// Reads one retained `<clinit>` program's switch-initialization line, when it holds exactly the
/// one javac shape.
pub(crate) fn class_source_assert_switch_line(
    ast: &ClassSourceMethodAst,
    field: &str,
    budget: &mut Budget,
) -> Result<Option<ClassSourceAssertSwitchLine>, crate::stop::StopReason> {
    crate::asserts::switch_line(&ast.projection.program.stmts, field, budget)
}

/// Emits one projected statement list of a member the assert projection rewrote, under the same
/// member context its own artifact was written in.
pub(crate) fn emit_class_source_assert_statements(
    ast: &ClassSourceMethodAst,
    statements: &[crate::ast::Stmt],
    budget: &mut Budget,
) -> Result<String, crate::stop::StopReason> {
    crate::emit::emit_class_source_statements(
        statements,
        &ast.projection.member,
        ast.projection.source_names(),
        1,
        budget,
    )
}

/// Emits the member's own retained statements unmodified, as the assert projection's baseline:
/// the caller checks this against the member's placed text before replacing it, so a body
/// another projection already claimed is never silently re-fetched.
pub(crate) fn class_source_assert_member_current(
    ast: &ClassSourceMethodAst,
    budget: &mut Budget,
) -> Result<String, crate::stop::StopReason> {
    crate::emit::emit_class_source_statements(
        &ast.projection.program.stmts,
        &ast.projection.member,
        ast.projection.source_names(),
        1,
        budget,
    )
}

/// The `<clinit>` program with its one switch-initialization line removed, when the program
/// holds exactly the one line shape. An empty remainder is the caller's signal that the whole
/// member goes.
pub(crate) fn class_source_assert_clinit_without_line(
    ast: &ClassSourceMethodAst,
    field: &str,
    budget: &mut Budget,
) -> Result<Option<Vec<crate::ast::Stmt>>, crate::stop::StopReason> {
    let Some(line) = crate::asserts::switch_line(&ast.projection.program.stmts, field, budget)?
    else {
        return Ok(None);
    };
    let mut statements = ast.projection.program.stmts.clone();
    statements.remove(line.position);
    Ok(Some(statements))
}

/// Project integer switch names and the admitted direct int-array initializer leaves.
/// `None` means the same-run AST proves no safe replacement; a stop is propagated before publish.
pub(crate) fn project_class_source_integer_constants(
    ast: &ClassSourceMethodAst,
    candidates: &[IntegerConstantName],
    returns_int: bool,
    returns_int_array: bool,
    budget: &mut Budget,
) -> Result<Option<crate::class_unit::sidecars::IntegerConstantProjection>, crate::stop::StopReason>
{
    use crate::ast::{ExprKind, StmtKind, SwitchLabels, Type};
    if !ast.projection.complete_code
        || candidates.is_empty()
        || ast.projection.parameter_names.iter().any(Option::is_none)
    {
        return Ok(None);
    }
    if returns_int_array {
        crate::stop::poll(
            budget,
            ast.projection
                .program
                .stmts
                .first()
                .map(|stmt| stmt.origin.primary().bci()),
        )?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(ast.projection.parameter_names.len())
                .unwrap_or(u64::MAX)
                .saturating_add(
                    u64::try_from(ast.projection.program.stmts.len()).unwrap_or(u64::MAX),
                ),
            None,
        )?;
    }
    let mut occupied = std::collections::HashSet::new();
    occupied.extend(ast.projection.parameter_names.iter().flatten().cloned());
    let mut pending: Vec<&crate::ast::Stmt> = ast.projection.program.stmts.iter().collect();
    while let Some(stmt) = pending.pop() {
        if returns_int_array {
            crate::stop::poll(budget, Some(stmt.origin.primary().bci()))?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                1,
                Some(stmt.origin.primary().bci()),
            )?;
        }
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(stmt.origin.primary().bci()),
        )?;
        match &stmt.kind {
            StmtKind::Declare { name, .. } | StmtKind::ForEach { name, .. } => {
                occupied.insert(name.clone());
            }
            _ => {}
        }
        match &stmt.kind {
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => {
                pending.extend(then_body);
                pending.extend(else_body);
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::ForEach { body, .. }
            | StmtKind::Synchronized { body, .. } => pending.extend(body),
            StmtKind::For {
                init, update, body, ..
            } => {
                pending.push(init);
                pending.push(update);
                pending.extend(body);
            }
            StmtKind::Switch { arms, .. } => {
                for arm in arms {
                    pending.extend(&arm.body);
                }
            }
            StmtKind::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                for resource in resources {
                    if returns_int_array {
                        let at = Some(stmt.origin.primary().bci());
                        crate::stop::poll(budget, at)?;
                        crate::stop::charge(
                            budget,
                            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                            1,
                            at,
                        )?;
                        crate::stop::charge(
                            budget,
                            jarde_reader::budget::CountedBudgetDimension::IrItems,
                            1,
                            at,
                        )?;
                    }
                    occupied.insert(resource.name.clone());
                }
                for catch in catches {
                    if returns_int_array {
                        let at = Some(stmt.origin.primary().bci());
                        crate::stop::poll(budget, at)?;
                        crate::stop::charge(
                            budget,
                            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                            1,
                            at,
                        )?;
                        crate::stop::charge(
                            budget,
                            jarde_reader::budget::CountedBudgetDimension::IrItems,
                            1,
                            at,
                        )?;
                    }
                    occupied.insert(catch.name.clone());
                    pending.extend(&catch.body);
                }
                pending.extend(body);
                pending.extend(finally_body.iter().flatten());
            }
            _ => {}
        }
    }
    let names: std::collections::HashMap<i64, &str> = if returns_int_array {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(candidates.len()).unwrap_or(u64::MAX),
            None,
        )?;
        let mut names = std::collections::HashMap::new();
        for candidate in candidates {
            crate::stop::poll(budget, None)?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                1,
                None,
            )?;
            if occupied.contains(&candidate.name) {
                continue;
            }
            if names
                .insert(i64::from(candidate.value), candidate.name.as_str())
                .is_some()
            {
                return Ok(None);
            }
        }
        names
    } else {
        candidates
            .iter()
            .filter(|candidate| !occupied.contains(&candidate.name))
            .map(|candidate| (i64::from(candidate.value), candidate.name.as_str()))
            .collect()
    };
    if names.is_empty() {
        return Ok(None);
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        program_node_count(&ast.projection.program),
        ast.projection
            .program
            .stmts
            .first()
            .map(|stmt| stmt.origin.primary().bci()),
    )?;
    let mut program = ast.projection.program.clone();
    let mut uses = Vec::new();
    let mut array_names_present = false;
    if returns_int_array
        && ast.projection.member.name.0 != b"<init>"
        && ast.projection.member.name.0 != b"<clinit>"
        && ast.projection.member.descriptor.0.ends_with(b")[I")
    {
        for stmt in &mut program.stmts {
            crate::stop::poll(budget, Some(stmt.origin.primary().bci()))?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                1,
                Some(stmt.origin.primary().bci()),
            )?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(stmt.origin.primary().bci()),
            )?;
            let StmtKind::Return {
                value: Some(returned),
            } = &mut stmt.kind
            else {
                continue;
            };
            let ExprKind::NewArray {
                element: Type::Int,
                lengths,
                initializers: Some(elements),
                total_dimensions: 1,
            } = &mut returned.kind
            else {
                continue;
            };
            if !lengths.is_empty() {
                continue;
            }
            for element in elements {
                crate::stop::poll(budget, Some(element.origin.primary().bci()))?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(element.origin.primary().bci()),
                )?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(element.origin.primary().bci()),
                )?;
                if element.presented != Some(Type::Int) {
                    continue;
                }
                let ExprKind::Integer(number) = &mut element.kind else {
                    continue;
                };
                let Some(name) = names.get(&*number) else {
                    continue;
                };
                let bci = element.origin.primary().bci();
                if element
                    .origin
                    .primary()
                    .method()
                    .is_some_and(|method| method != &ast.projection.member)
                {
                    return Ok(None);
                }
                let mut instruction_bci_found = false;
                for instruction_bci in &ast.projection.instruction_bcis {
                    crate::stop::poll(budget, Some(bci))?;
                    crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(bci),
                    )?;
                    if *instruction_bci == bci {
                        instruction_bci_found = true;
                        break;
                    }
                }
                if !instruction_bci_found {
                    return Ok(None);
                }
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    2,
                    Some(bci),
                )?;
                let name_for_use = (*name).to_owned();
                let name_for_ast = name_for_use.clone();
                let value = *number;
                uses.push(IntegerConstantNameUse {
                    name: name_for_use,
                    bci,
                    case_label: false,
                    body_range: Some(0..0),
                });
                array_names_present = true;
                element.kind = ExprKind::IntegerConstantName {
                    name: name_for_ast,
                    value,
                };
            }
        }
    }
    let mut pending: Vec<&mut crate::ast::Stmt> = program.stmts.iter_mut().collect();
    while let Some(stmt) = pending.pop() {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(stmt.origin.primary().bci()),
        )?;
        match &mut stmt.kind {
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => {
                pending.extend(then_body);
                pending.extend(else_body);
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::ForEach { body, .. }
            | StmtKind::Synchronized { body, .. } => pending.extend(body),
            StmtKind::For {
                init, update, body, ..
            } => {
                pending.push(init);
                pending.push(update);
                pending.extend(body);
            }
            StmtKind::Switch { value, arms } => {
                if value.presented == Some(Type::Int) {
                    for arm in arms.iter_mut() {
                        if arm.labels.is_some() {
                            continue;
                        }
                        let labels: Vec<String> = arm
                            .keys
                            .iter()
                            .map(|key| {
                                names
                                    .get(key)
                                    .map_or_else(|| key.to_string(), |name| (*name).to_owned())
                            })
                            .collect();
                        let replaced = arm
                            .keys
                            .iter()
                            .zip(&labels)
                            .any(|(key, label)| *label != key.to_string());
                        if replaced {
                            for (key, label) in arm.keys.iter().zip(&labels) {
                                if *label != key.to_string() {
                                    uses.push(IntegerConstantNameUse {
                                        name: label.clone(),
                                        bci: stmt.origin.primary().bci(),
                                        case_label: true,
                                        body_range: None,
                                    });
                                }
                            }
                            arm.labels = Some(SwitchLabels::Integer(labels));
                        }
                        if returns_int
                            && !arm.keys.is_empty()
                            && let [direct] = arm.body.as_mut_slice()
                            && let StmtKind::Return {
                                value: Some(returned),
                            } = &mut direct.kind
                            && returned.presented == Some(Type::Int)
                            && let ExprKind::Integer(number) = returned.kind
                            && let Some(name) = names.get(&number)
                        {
                            uses.push(IntegerConstantNameUse {
                                name: (*name).to_owned(),
                                bci: returned.origin.primary().bci(),
                                case_label: false,
                                body_range: None,
                            });
                            returned.kind = ExprKind::IntegerConstantName {
                                name: (*name).to_owned(),
                                value: number,
                            };
                        }
                        pending.extend(&mut arm.body);
                    }
                } else {
                    for arm in arms {
                        pending.extend(&mut arm.body);
                    }
                }
            }
            StmtKind::Try {
                catches,
                body,
                finally_body,
                ..
            } => {
                for catch in catches {
                    pending.extend(&mut catch.body);
                }
                pending.extend(body);
                pending.extend(finally_body.iter_mut().flatten());
            }
            _ => {}
        }
    }
    if uses.is_empty() {
        return Ok(None);
    }
    let body = crate::emit::emit_class_source_statements(
        &program.stmts,
        &ast.projection.member,
        ast.projection.source_names(),
        1,
        budget,
    )?;
    if array_names_present {
        let map = crate::emit::replay_class_source_statement_segments(
            &program.stmts,
            &ast.projection.member,
            ast.projection.source_names(),
            1,
            &body,
            budget,
        )?;
        let mut assigned: Vec<std::ops::Range<usize>> = Vec::new();
        for use_site in &mut uses {
            if use_site.body_range.is_none() {
                continue;
            }
            let mut matched = None;
            for segment in map.segments() {
                crate::stop::poll(budget, Some(use_site.bci))?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(use_site.bci),
                )?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(use_site.bci),
                )?;
                let primary = segment.origin().primary();
                if primary.bci() == use_site.bci
                    && primary.method() == Some(&ast.projection.member)
                    && segment.text(&body) == use_site.name
                {
                    if matched.is_some() {
                        return Ok(None);
                    }
                    matched = Some(segment.start()..segment.end());
                }
            }
            let Some(range) = matched else {
                return Ok(None);
            };
            for previous in &assigned {
                crate::stop::poll(budget, Some(use_site.bci))?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(use_site.bci),
                )?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(use_site.bci),
                )?;
                if previous.start < range.end && range.start < previous.end {
                    return Ok(None);
                }
            }
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(use_site.bci),
            )?;
            assigned.push(range.clone());
            use_site.body_range = Some(range);
        }
    }
    let original_body = if array_names_present {
        Some(crate::emit::emit_class_source_statements(
            &ast.projection.program.stmts,
            &ast.projection.member,
            ast.projection.source_names(),
            1,
            budget,
        )?)
    } else {
        None
    };
    Ok(Some((body, uses, original_body)))
}

/// The BCI of the one statically proved field write in the narrow anonymous constructor shape.
pub(crate) fn class_source_anonymous_constructor_initializer_bci(
    ast: &ClassSourceMethodAst,
) -> Option<ClassSourceAnonymousConstructorInitializer> {
    ast.projection.anonymous_constructor_initializer_bci.clone()
}

/// Emits only the initializer statement selected by the same-run constructor proof.
pub(crate) fn emit_class_source_anonymous_constructor_initializer(
    ast: &ClassSourceMethodAst,
    bci: u32,
    budget: &mut Budget,
) -> Result<Option<String>, crate::stop::StopReason> {
    let Some(statement) = ast.projection.program.stmts.iter().find(|statement| {
        statement.origin.primary().bci() == bci
            && matches!(statement.kind, crate::ast::StmtKind::FieldAssign { .. })
    }) else {
        return Ok(None);
    };
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(bci),
    )?;
    crate::stop::poll(budget, Some(bci))?;
    crate::emit::emit_class_source_statements(
        std::slice::from_ref(statement),
        &ast.projection.member,
        ast.projection.source_names(),
        4,
        budget,
    )
    .map(Some)
}

/// The proved instance-block body of one anonymous subclass constructor, as the double-brace
/// allocation point presents it (change `recover-double-brace-allocation-site`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAnonymousInstanceBlock {
    /// Every top-level statement the constructor runs after its call, minus the certified capture
    /// store and the closing `return`, emitted at the requested indentation.
    pub(crate) text: String,
    /// How many of the constructor's leading parameters the call forwards, in order. The
    /// double-brace form re-states the *allocation's* arguments as the superclass constructor's
    /// own, so this count is what closes the two lists against each other: the site's arguments
    /// are the constructor's parameters, and the call forwards its leading ones.
    pub(crate) forwarded_parameters: usize,
}

/// Emits the instance-block statements of one proved anonymous constructor: every top-level
/// statement after the constructor call, minus the certified capture store and the closing
/// `return`, with every proved read of the capture field re-spelled as the allocation site's own
/// local.
///
/// # What the shape is, and why every conjunct is read and not assumed
///
/// javac compiles an anonymous subclass of a superclass as: the synthetic capture stores, the
/// `super(…)` call, the instance initializer's statements — and a closing `return`. The
/// double-brace source form re-creates all of that from one expression, so the reading has to
/// state which statements the block owns and that the form's own re-creation cannot differ:
///
/// * the call is the constructor's own **prologue**, at top level and unique, and everything
///   before it is the certified capture store the caller's proof named (`capture_write_bci`);
/// * the body is everything after the call, minus that same store (the certified group may sit
///   after the call as well as before it) and minus the closing `return`; an **empty** body is not
///   this shape — the double-brace form is the *block*, and a constructor with nothing to run is
///   the empty class body the existing anonymous-superclass presentation already writes;
/// * the call's arguments are the constructor's own **leading parameters, in order**. The form
///   re-states the allocation's arguments in that order, so a call that reads anything else would
///   compile into a program the class file does not have;
/// * the block is placed in the **enclosing method's scope**, so nothing in it may name a thing
///   that scope does not resolve the same way: a read of one of the constructor's parameters
///   (other than through the capture field, which is re-spelled), a `return` — illegal in an
///   initializer — a pool-form allocation (`X$1$1` is not a source name), and a local declaration
///   that would shadow one of the caller's reserved names are each a refusal rather than a text
///   that silently means something else.
pub(crate) fn emit_class_source_anonymous_instance_block(
    ast: &ClassSourceMethodAst,
    capture_write_bci: Option<u32>,
    capture_reads: &[CapturedParameterReadInput],
    reserved_names: &[String],
    indentation: usize,
    budget: &mut Budget,
) -> Result<Option<ClassSourceAnonymousInstanceBlock>, crate::stop::StopReason> {
    let statements = &ast.projection.program.stmts;
    if ast.projection.program.ragged || ast.projection.program.statements != statements.len() {
        return Ok(None);
    }
    let mut prologue = None;
    for (index, statement) in statements.iter().enumerate() {
        if matches!(
            statement.kind,
            StmtKind::ConstructorCall {
                target: ConstructorTarget::Super,
                ..
            }
        ) {
            if prologue.is_some() {
                return Ok(None);
            }
            prologue = Some(index);
        }
    }
    let Some(prologue) = prologue else {
        return Ok(None);
    };
    if statements[..prologue]
        .iter()
        .any(|statement| Some(statement.origin.primary().bci()) != capture_write_bci)
    {
        return Ok(None);
    }
    let Some((closing, body)) = statements[prologue + 1..].split_last() else {
        return Ok(None);
    };
    if !matches!(closing.kind, StmtKind::Return { value: None }) {
        return Ok(None);
    }
    let body: Vec<&crate::ast::Stmt> = body
        .iter()
        .filter(|statement| Some(statement.origin.primary().bci()) != capture_write_bci)
        .collect();
    if body.is_empty() {
        return Ok(None);
    }
    let StmtKind::ConstructorCall { args, .. } = &statements[prologue].kind else {
        unreachable!("the prologue was matched as a constructor call")
    };
    let parameters = &ast.projection.parameter_names;
    if args.len() > parameters.len() {
        return Ok(None);
    }
    let leading: Vec<&str> = parameters[..args.len()]
        .iter()
        .map(|name| name.as_deref())
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if leading.len() != args.len()
        || args.iter().zip(&leading).any(
            |(argument, name)| !matches!(&argument.kind, ExprKind::Local(local) if local == name),
        )
    {
        return Ok(None);
    }
    let mut findings = InstanceBlockFindings::default();
    for statement in &body {
        instance_block_findings(statement, &mut findings, budget)?;
    }
    let named: std::collections::BTreeSet<&str> = parameters
        .iter()
        .filter_map(|name| name.as_deref())
        .collect();
    if findings
        .reads
        .iter()
        .any(|read| named.contains(read.as_str()))
        || findings.declares.iter().any(|declared| {
            named.contains(declared.as_str()) || reserved_names.iter().any(|name| name == declared)
        })
        || findings.pool_form_allocation
        || findings.returns
    {
        return Ok(None);
    }
    // The capture reads are re-spelled before the emission: the block reads the *enclosing*
    // method's local, which is the value javac's own recapture would hand the recompiled
    // anonymous class. A read the proof lists that does not map to exactly one field expression
    // in this AST keeps the physical presentation.
    let projected =
        match project_class_source_converted_parameter_reads(ast, capture_reads, budget)? {
            Some(projected) => projected,
            None if capture_reads.is_empty() => (*ast).clone(),
            None => return Ok(None),
        };
    let projected_statements = &projected.projection.program.stmts;
    if projected_statements.len() != statements.len() {
        return Ok(None);
    }
    let projected_body: Vec<crate::ast::Stmt> = projected_statements
        [prologue + 1..projected_statements.len() - 1]
        .iter()
        .filter(|statement| Some(statement.origin.primary().bci()) != capture_write_bci)
        .cloned()
        .collect();
    let text = crate::emit::emit_class_source_statements(
        &projected_body,
        &projected.projection.member,
        projected.projection.source_names(),
        indentation,
        budget,
    )?;
    Ok(Some(ClassSourceAnonymousInstanceBlock {
        text,
        forwarded_parameters: args.len(),
    }))
}

/// What an instance block emitted into the enclosing method's scope must not carry, each read
/// from the same-run AST: a read of a name that scope may not resolve to the same thing, a local
/// declaration that would shadow one, a pool-form allocation, and a `return` an initializer may
/// not hold.
#[derive(Default)]
struct InstanceBlockFindings {
    /// Every local name the block reads.
    reads: Vec<String>,
    /// Every local name the block declares or assigns.
    declares: Vec<String>,
    /// Whether the block allocates a type whose name is the pool form (`X$1$1`).
    pool_form_allocation: bool,
    /// Whether the block holds a `return`, at any depth.
    returns: bool,
}

/// Reads one statement subtree into [`InstanceBlockFindings`]. Every charge is per node, so a
/// block that does not close is a stop the caller sees rather than a silent admission.
fn instance_block_findings(
    statement: &crate::ast::Stmt,
    findings: &mut InstanceBlockFindings,
    budget: &mut Budget,
) -> Result<(), crate::stop::StopReason> {
    let mut statements = vec![statement];
    let mut expressions: Vec<&Expr> = Vec::new();
    while let Some(statement) = statements.pop() {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(statement.origin.primary().bci()),
        )?;
        crate::stop::poll(budget, Some(statement.origin.primary().bci()))?;
        use StmtKind as K;
        match &statement.kind {
            K::Declare { name, value, .. } => {
                findings.declares.push(name.clone());
                expressions.extend(value.iter());
            }
            K::Assign { name, value } => {
                findings.declares.push(name.clone());
                expressions.push(value);
            }
            K::Expr(value) | K::Throw { value } => expressions.push(value),
            K::FieldAssign {
                receiver, value, ..
            } => {
                expressions.extend(receiver.iter());
                expressions.push(value);
            }
            K::IndexAssign {
                array,
                index,
                value,
                ..
            } => expressions.extend([array, index, value]),
            K::ConstructorCall { args, .. } => expressions.extend(args),
            K::Return { value } => {
                findings.returns = true;
                expressions.extend(value.iter());
            }
            K::Assert { cond, message } => {
                expressions.push(cond);
                expressions.extend(message.iter());
            }
            K::If {
                cond,
                then_body,
                else_body,
            } => {
                expressions.push(cond);
                statements.extend(then_body);
                statements.extend(else_body);
            }
            K::While { cond, body, .. } | K::DoWhile { cond, body, .. } => {
                expressions.push(cond);
                statements.extend(body);
            }
            K::For {
                init,
                cond,
                update,
                body,
                ..
            } => {
                statements.push(init);
                statements.push(update);
                expressions.push(cond);
                statements.extend(body);
            }
            K::ForEach {
                name,
                iterable,
                body,
                ..
            } => {
                findings.declares.push(name.clone());
                expressions.push(iterable);
                statements.extend(body);
            }
            K::Switch { value, arms } => {
                expressions.push(value);
                for arm in arms {
                    statements.extend(&arm.body);
                }
            }
            K::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                for resource in resources {
                    findings.declares.push(resource.name.clone());
                    expressions.push(&resource.value);
                }
                for catch in catches {
                    findings.declares.push(catch.name.clone());
                    statements.extend(&catch.body);
                }
                statements.extend(body);
                statements.extend(finally_body.iter().flatten());
            }
            K::Synchronized { lock, body } => {
                expressions.push(lock);
                statements.extend(body);
            }
            K::Break { .. } | K::Continue { .. } | K::Fallback { .. } => {}
        }
    }
    while let Some(expression) = expressions.pop() {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(expression.origin.primary().bci()),
        )?;
        use ExprKind as E;
        match &expression.kind {
            E::Local(name) => findings.reads.push(name.clone()),
            E::LocalAssign { name, value, .. } => {
                findings.declares.push(name.clone());
                expressions.push(value);
            }
            E::ArrayAssign { target, value, .. } => {
                expressions.push(target);
                expressions.push(value);
            }
            E::Call { receiver, args, .. } => {
                expressions.extend(receiver.iter().map(|receiver| &**receiver));
                expressions.extend(args);
            }
            E::New {
                ty,
                qualifier,
                args,
                ..
            } => {
                findings.pool_form_allocation |= ty.contains('$');
                expressions.extend(qualifier.iter().map(|qualifier| &**qualifier));
                expressions.extend(args);
            }
            E::Lambda {
                body: crate::ast::LambdaBody::Expression(body),
                ..
            } => expressions.push(body),
            // A lambda's block is a nested lexical boundary of the text: its statements are read
            // like any other statements.
            E::Lambda {
                body: crate::ast::LambdaBody::Block(stmts),
                ..
            } => statements.extend(stmts),
            E::MethodReference { qualifier, .. } => expressions.push(qualifier),
            E::Field { receiver, .. } => expressions.push(receiver),
            E::Index { array, index } => expressions.extend([&**array, &**index]),
            E::PostfixUpdate { target, .. } | E::PrefixUpdate { target, .. } => {
                expressions.push(target)
            }
            E::ArrayLength { array } => expressions.push(array),
            E::NewArray {
                lengths,
                initializers,
                ..
            } => {
                expressions.extend(lengths);
                expressions.extend(initializers.iter().flatten());
            }
            E::Binary { left, right, .. } => expressions.extend([&**left, &**right]),
            E::Conditional {
                test,
                when_true,
                when_false,
            } => expressions.extend([&**test, &**when_true, &**when_false]),
            E::IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                expressions.push(selector);
                expressions.extend(arms.iter().map(|arm| &arm.value));
                expressions.push(default);
            }
            E::TypeSwitch {
                selector,
                arms,
                default,
            } => {
                expressions.push(selector);
                expressions.extend(arms.iter().flat_map(|arm| arm.expressions()));
                if let Some(default) = default {
                    expressions.push(default);
                }
            }
            E::Concat { parts } => expressions.extend(parts.iter().map(|part| &part.value)),
            E::Cast { value, .. } => expressions.push(value),
            E::Not { value } | E::Neg { value } => expressions.push(value),
            E::InstanceOf { value, .. } => expressions.push(value),
            E::Integer(_)
            | E::IntegerConstantName { .. }
            | E::Boolean(_)
            | E::Long(_)
            | E::Float(_)
            | E::Double(_)
            | E::Str(_)
            | E::Null
            | E::ClassLiteral { .. }
            | E::Path(_)
            | E::QualifiedThis { .. }
            | E::Super { .. } => {}
        }
    }
    Ok(())
}

/// Projects only the exact field-read expressions certified by a class-source capture proof.
/// The AST is the same-run sidecar: this pass does not reanalyze or recover the method again.
pub(crate) fn project_class_source_captured_outer_reads(
    ast: &ClassSourceMethodAst,
    reads: &[CapturedOuterReadInput],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    let reads = reads
        .iter()
        .map(CapturedReadReplacement::Outer)
        .collect::<Vec<_>>();
    project_class_source_captured_reads(ast, &reads, CaptureReadAnchor::Field, budget)
}

/// Projects only the exact field-read expressions certified as a root parameter capture.
pub(crate) fn project_class_source_captured_parameter_reads(
    ast: &ClassSourceMethodAst,
    reads: &[CapturedParameterReadInput],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    let reads = reads
        .iter()
        .map(CapturedReadReplacement::Parameter)
        .collect::<Vec<_>>();
    project_class_source_captured_reads(ast, &reads, CaptureReadAnchor::Field, budget)
}

/// [`project_class_source_captured_parameter_reads`] with one conversion admitted over the field:
/// the reading the double-brace allocation point states (change
/// `recover-double-brace-allocation-site`), whose reads sit in the companion constructor's block
/// statements — mostly argument positions the build converts explicitly.
pub(crate) fn project_class_source_converted_parameter_reads(
    ast: &ClassSourceMethodAst,
    reads: &[CapturedParameterReadInput],
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    let reads = reads
        .iter()
        .map(CapturedReadReplacement::Parameter)
        .collect::<Vec<_>>();
    project_class_source_captured_reads(ast, &reads, CaptureReadAnchor::Converted, budget)
}

enum CapturedReadReplacement<'a> {
    Outer(&'a CapturedOuterReadInput),
    Parameter(&'a CapturedParameterReadInput),
}

/// Which node a proved capture read's anchor may sit on, as the containment pattern every
/// widening in this family keeps: one reading admits one new shape only for the path whose slice
/// proved it, so a widening on one slice never opens another slice's acceptance set as a side
/// effect.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureReadAnchor {
    /// The field expression itself: the reading every companion-body projection states, because
    /// the reads it re-spells sit where the child's own body wrote them.
    Field,
    /// The field expression, or one `Cast` over it. The build wraps a value in an explicit cast to
    /// preserve an argument position's conversion, so a read of `add(Object)`'s argument is
    /// `(java.lang.Object) this.val$x` — the field is one node inside the conversion, and the
    /// conversion stays written around the local the read is re-spelled as. The double-brace
    /// allocation point reads a companion's constructor, whose block statements are mostly
    /// argument positions, so it states this reading.
    Converted,
}

impl CapturedReadReplacement<'_> {
    fn method(&self) -> &PhysicalMethodId {
        match self {
            Self::Outer(read) => &read.method,
            Self::Parameter(read) => &read.method,
        }
    }

    fn read_bci(&self) -> u32 {
        match self {
            Self::Outer(read) => read.read_bci,
            Self::Parameter(read) => read.read_bci,
        }
    }
}

fn project_class_source_captured_reads(
    ast: &ClassSourceMethodAst,
    reads: &[CapturedReadReplacement<'_>],
    anchor: CaptureReadAnchor,
    budget: &mut Budget,
) -> Result<Option<ClassSourceMethodAst>, crate::stop::StopReason> {
    if reads.is_empty() {
        return Ok(None);
    }
    let method = &ast.projection.member;
    let mut expected = std::collections::BTreeMap::new();
    for read in reads {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(read.read_bci()),
        )?;
        crate::stop::poll(budget, Some(read.read_bci()))?;
        if read.method() != method || expected.insert(read.read_bci(), read).is_some() {
            return Ok(None);
        }
    }
    // Account for the complete AST before allocating its clone. The visitor below also
    // charges each node as it examines it, so both peak memory and traversal work stay bounded.
    let node_count = program_node_count(&ast.projection.program);
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        node_count,
        ast.projection
            .program
            .stmts
            .first()
            .map(|stmt| stmt.origin.primary().bci()),
    )?;
    crate::stop::poll(
        budget,
        ast.projection
            .program
            .stmts
            .first()
            .map(|stmt| stmt.origin.primary().bci()),
    )?;
    let mut projection = (*ast.projection).clone();
    let mut matched = std::collections::BTreeMap::<u32, usize>::new();
    for statement in &mut projection.program.stmts {
        project_captured_stmt(statement, &expected, anchor, &mut matched, budget)?;
    }
    if expected.keys().any(|bci| matched.get(bci) != Some(&1))
        || matched
            .iter()
            .any(|(bci, count)| !expected.contains_key(bci) || *count != 1)
    {
        return Ok(None);
    }
    Ok(Some(ClassSourceMethodAst {
        projection: std::sync::Arc::new(projection),
    }))
}

fn project_captured_stmt(
    stmt: &mut crate::ast::Stmt,
    expected: &std::collections::BTreeMap<u32, &CapturedReadReplacement<'_>>,
    anchor: CaptureReadAnchor,
    matched: &mut std::collections::BTreeMap<u32, usize>,
    budget: &mut Budget,
) -> Result<(), crate::stop::StopReason> {
    use crate::ast::StmtKind;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(stmt.origin.primary().bci()),
    )?;
    crate::stop::poll(budget, Some(stmt.origin.primary().bci()))?;
    match &mut stmt.kind {
        StmtKind::Declare { value, .. } => value
            .iter_mut()
            .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?,
        StmtKind::Assign { value, .. } | StmtKind::Expr(value) | StmtKind::Throw { value } => {
            project_captured_expr(value, expected, anchor, matched, budget)?
        }
        StmtKind::Assert { cond, message } => {
            project_captured_expr(cond, expected, anchor, matched, budget)?;
            if let Some(message) = message {
                project_captured_expr(message, expected, anchor, matched, budget)?;
            }
        }
        StmtKind::FieldAssign {
            receiver, value, ..
        } => {
            receiver
                .iter_mut()
                .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?;
            project_captured_expr(value, expected, anchor, matched, budget)?;
        }
        StmtKind::IndexAssign {
            array,
            index,
            value,
            ..
        } => {
            project_captured_expr(array, expected, anchor, matched, budget)?;
            project_captured_expr(index, expected, anchor, matched, budget)?;
            project_captured_expr(value, expected, anchor, matched, budget)?;
        }
        StmtKind::ConstructorCall { args, .. } => args
            .iter_mut()
            .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?,
        StmtKind::Return { value } => value
            .iter_mut()
            .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?,
        StmtKind::If {
            cond,
            then_body,
            else_body,
        } => {
            project_captured_expr(cond, expected, anchor, matched, budget)?;
            project_captured_stmts(then_body, expected, anchor, matched, budget)?;
            project_captured_stmts(else_body, expected, anchor, matched, budget)?;
        }
        StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
            project_captured_expr(cond, expected, anchor, matched, budget)?;
            project_captured_stmts(body, expected, anchor, matched, budget)?;
        }
        StmtKind::For {
            init,
            cond,
            update,
            body,
            ..
        } => {
            project_captured_stmt(init, expected, anchor, matched, budget)?;
            project_captured_expr(cond, expected, anchor, matched, budget)?;
            project_captured_stmt(update, expected, anchor, matched, budget)?;
            project_captured_stmts(body, expected, anchor, matched, budget)?;
        }
        StmtKind::ForEach { iterable, body, .. } => {
            project_captured_expr(iterable, expected, anchor, matched, budget)?;
            project_captured_stmts(body, expected, anchor, matched, budget)?;
        }
        StmtKind::Switch { value, arms } => {
            project_captured_expr(value, expected, anchor, matched, budget)?;
            for arm in arms {
                project_captured_stmts(&mut arm.body, expected, anchor, matched, budget)?;
            }
        }
        StmtKind::Try {
            resources,
            catches,
            body,
            finally_body,
        } => {
            for resource in resources {
                project_captured_expr(&mut resource.value, expected, anchor, matched, budget)?;
            }
            project_captured_stmts(body, expected, anchor, matched, budget)?;
            for catch in catches {
                project_captured_stmts(&mut catch.body, expected, anchor, matched, budget)?;
            }
            if let Some(body) = finally_body {
                project_captured_stmts(body, expected, anchor, matched, budget)?;
            }
        }
        StmtKind::Synchronized { lock, body } => {
            project_captured_expr(lock, expected, anchor, matched, budget)?;
            project_captured_stmts(body, expected, anchor, matched, budget)?;
        }
        StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
    }
    Ok(())
}

fn project_captured_stmts(
    stmts: &mut [crate::ast::Stmt],
    expected: &std::collections::BTreeMap<u32, &CapturedReadReplacement<'_>>,
    anchor: CaptureReadAnchor,
    matched: &mut std::collections::BTreeMap<u32, usize>,
    budget: &mut Budget,
) -> Result<(), crate::stop::StopReason> {
    for stmt in stmts {
        project_captured_stmt(stmt, expected, anchor, matched, budget)?;
    }
    Ok(())
}

fn project_captured_expr(
    expr: &mut Expr,
    expected: &std::collections::BTreeMap<u32, &CapturedReadReplacement<'_>>,
    anchor: CaptureReadAnchor,
    matched: &mut std::collections::BTreeMap<u32, usize>,
    budget: &mut Budget,
) -> Result<(), crate::stop::StopReason> {
    use crate::ast::ExprKind;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(expr.origin.primary().bci()),
    )?;
    crate::stop::poll(budget, Some(expr.origin.primary().bci()))?;
    if let Some(read) = expected.get(&expr.origin.primary().bci()) {
        let valid_field = match read {
            CapturedReadReplacement::Outer(read) => &read.field_name,
            CapturedReadReplacement::Parameter(read) => &read.field_name,
        };
        if let ExprKind::Field { receiver, name } = &expr.kind
            && matches!(receiver.kind, ExprKind::Local(ref local) if local == "this")
            && &JvmBytes::from_unicode(name) == valid_field
        {
            match read {
                CapturedReadReplacement::Outer(read) => {
                    *matched.entry(read.read_bci).or_default() += 1;
                    expr.kind = ExprKind::QualifiedThis {
                        qualifier: read.outer_source_name.clone(),
                    };
                    expr.presented = Some(Type::Reference(read.outer_source_name.clone()));
                }
                CapturedReadReplacement::Parameter(read) => {
                    *matched.entry(read.read_bci).or_default() += 1;
                    expr.kind = ExprKind::Local(read.parameter_name.clone());
                    expr.presented = read.parameter_presented.clone();
                }
            }
            return Ok(());
        }
        // The anchor may sit on one conversion the position wrote rather than on the field
        // itself: the `Cast` the build inserts to preserve an argument position's conversion
        // carries the read's own anchor and holds the field expression one node in.
        if anchor == CaptureReadAnchor::Converted
            && let ExprKind::Cast { value, .. } = &mut expr.kind
        {
            project_captured_expr(value, expected, anchor, matched, budget)?;
            return Ok(());
        }
        *matched.entry(read.read_bci()).or_default() += 2;
        return Ok(());
    }
    match &mut expr.kind {
        ExprKind::LocalAssign { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::PostfixUpdate { target: value, .. }
        | ExprKind::PrefixUpdate { target: value, .. }
        | ExprKind::ArrayLength { array: value }
        | ExprKind::Cast { value, .. }
        | ExprKind::Not { value }
        | ExprKind::Neg { value } => {
            project_captured_expr(value, expected, anchor, matched, budget)?
        }
        ExprKind::ArrayAssign { target, value, .. } => {
            project_captured_expr(target, expected, anchor, matched, budget)?;
            project_captured_expr(value, expected, anchor, matched, budget)?;
        }
        ExprKind::Call { receiver, args, .. } => {
            receiver
                .iter_mut()
                .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?;
            args.iter_mut()
                .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?;
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            qualifier
                .iter_mut()
                .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?;
            args.iter_mut()
                .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?;
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Expression(body),
            ..
        }
        | ExprKind::MethodReference {
            qualifier: body, ..
        } => project_captured_expr(body, expected, anchor, matched, budget)?,
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Block(stmts),
            ..
        } => project_captured_stmts(stmts, expected, anchor, matched, budget)?,
        ExprKind::Field { receiver, .. } => {
            project_captured_expr(receiver, expected, anchor, matched, budget)?
        }
        ExprKind::Index { array, index } => {
            project_captured_expr(array, expected, anchor, matched, budget)?;
            project_captured_expr(index, expected, anchor, matched, budget)?;
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            lengths
                .iter_mut()
                .try_for_each(|e| project_captured_expr(e, expected, anchor, matched, budget))?;
            if let Some(values) = initializers {
                values.iter_mut().try_for_each(|e| {
                    project_captured_expr(e, expected, anchor, matched, budget)
                })?;
            }
        }
        ExprKind::Binary { left, right, .. } => {
            project_captured_expr(left, expected, anchor, matched, budget)?;
            project_captured_expr(right, expected, anchor, matched, budget)?;
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            project_captured_expr(test, expected, anchor, matched, budget)?;
            project_captured_expr(when_true, expected, anchor, matched, budget)?;
            project_captured_expr(when_false, expected, anchor, matched, budget)?;
        }
        ExprKind::Concat { parts } => parts.iter_mut().try_for_each(|part| {
            project_captured_expr(&mut part.value, expected, anchor, matched, budget)
        })?,
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            project_captured_expr(selector, expected, anchor, matched, budget)?;
            for arm in arms {
                project_captured_expr(&mut arm.value, expected, anchor, matched, budget)?;
            }
            project_captured_expr(default, expected, anchor, matched, budget)?;
        }
        // Pattern bindings open scopes this projection does not follow, so guards and arm results are
        // left as they are: a captured read inside them stays unmatched, and the caller's
        // every-read-matched check keeps the physical presentation. The selector is an ordinary
        // expression of the enclosing scope and is projected like any other.
        ExprKind::TypeSwitch { selector, .. } => {
            project_captured_expr(selector, expected, anchor, matched, budget)?;
        }
        ExprKind::Local(_)
        | ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
    }
    Ok(())
}

/// Re-emits the proved root method while replacing only the exact direct-return allocation node
/// with the staged anonymous class methods. The physical root AST owns the resulting return and
/// allocation statement; the class-source writer never invents either expression.
pub(crate) fn emit_class_source_anonymous_return(
    ast: &ClassSourceMethodAst,
    allocation_bci: u32,
    allocation_type: &str,
    source_type: &str,
    methods: &str,
    hidden_outer_argument_bci: Option<u32>,
    budget: &mut Budget,
) -> Result<Option<ClassSourceAnonymousReturn>, crate::stop::StopReason> {
    emit_class_source_anonymous_return_at(
        ast,
        crate::emit::AnonymousOverride {
            allocation_bci,
            allocation_type,
            source_type,
            methods,
            hidden_outer_argument_bci,
            closing_indent: "        ",
        },
        2,
        budget,
    )
}

/// The exact root-method body and expression range emitted for one selected anonymous allocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceAnonymousReturn {
    pub(crate) text: String,
    pub(crate) expression_range: std::ops::Range<usize>,
}

/// Nested form of [`emit_class_source_anonymous_return`] with an explicit AST/body indentation.
pub(crate) fn emit_class_source_anonymous_return_at(
    ast: &ClassSourceMethodAst,
    anonymous_override: crate::emit::AnonymousOverride<'_>,
    indentation: usize,
    budget: &mut Budget,
) -> Result<Option<ClassSourceAnonymousReturn>, crate::stop::StopReason> {
    let (text, matched, range) = crate::emit::emit_class_source_anonymous_return(
        &ast.projection.program.stmts,
        &ast.projection.member,
        ast.projection.source_names(),
        indentation,
        anonymous_override,
        budget,
    )?;
    Ok(if matched {
        range.map(|(start, end)| ClassSourceAnonymousReturn {
            text,
            expression_range: start..end,
        })
    } else {
        None
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceMethodAstSource {
    pub(crate) program: crate::build::Program,
    /// Node identities in this alternative belong only to this owned arena.
    pub(crate) declared_types: Option<std::sync::Arc<DeclaredGenericTypes>>,
    /// Why [`Self::declared_types`] is `None`, as the staging request's
    /// `RecoveryRequest.declared_types_cause` stated it. The envelope a re-emission writes must
    /// repeat the same comment line the committing pass wrote from the same value, so a member
    /// whose current text is compared against this emission matches it byte for byte.
    pub(crate) declared_types_cause: Option<DeclaredTypesCause>,
    pub(crate) member: jarde_reader::model::PhysicalMethodId,
    /// The same-read declaration shares its complete raw row set with every re-emission.
    pub(crate) declaring_class: Option<crate::facts::DeclaringClass>,
    /// The presentation name assigned to each descriptor parameter slot, in descriptor order.
    /// `None` means a reused slot did not have one unambiguous whole-slot name.
    pub(crate) parameter_names: Vec<Option<String>>,
    /// Physical local slot for each descriptor-order formal name.
    pub(crate) parameter_slots: Vec<u16>,
    pub(crate) complete_code: bool,
    pub(crate) has_exception_handlers: bool,
    pub(crate) instruction_count: usize,
    /// Every physical instruction BCI observed in the complete Code attribute. A certificate
    /// compares this exact set to the admitted AST anchors; a matching node count is insufficient.
    pub(crate) instruction_bcis: Vec<u32>,
    /// The opcode at each corresponding BCI, retained from the same complete Code read so source
    /// proofs can distinguish physical checkcasts from derived presentation wrappers.
    pub(crate) instruction_opcodes: Vec<(u32, u8)>,
    /// Decoded invocation targets, tied to their physical instruction BCIs.
    pub(crate) call_targets: Vec<(u32, u8, crate::facts::CallTarget)>,
    pub(crate) anonymous_constructor_initializer_bci:
        Option<ClassSourceAnonymousConstructorInitializer>,
    /// Same-run verified constructor prologue, retained only for generic-call proofs. The public
    /// `RuleDetails` selection may omit this record even though the body and SSA were recovered.
    pub(crate) generic_call_init: Option<crate::init::InitRecord>,
    /// Complete same-run instance-field write inventory, present only when every physical write
    /// was claimed. `None` means unavailable or incomplete.
    pub(crate) instance_field_write_evidence: Option<Vec<crate::field::Evidence>>,
    #[cfg(any(test, feature = "test-support"))]
    observation: crate::observation::Token,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceArrayConstructorCandidate {
    pub(crate) member: jarde_reader::model::PhysicalMethodId,
    pub(crate) helper: jarde_reader::model::PhysicalMethodId,
    pub(crate) helper_owner: jarde_reader::model::JvmBytes,
    pub(crate) bootstrap_index: u16,
    pub(crate) implementation_index: u16,
    pub(crate) sites: Vec<ArrayConstructorProjectionSite>,
    pub(crate) projection: std::sync::Arc<ArrayConstructorProjectionSource>,
    #[cfg(any(test, feature = "test-support"))]
    observation: crate::observation::Token,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceLambdaHelperCandidate {
    pub(crate) member: jarde_reader::model::PhysicalMethodId,
    pub(crate) helper: jarde_reader::model::PhysicalMethodId,
    pub(crate) helper_owner: jarde_reader::model::JvmBytes,
    pub(crate) bootstrap_index: u16,
    pub(crate) implementation_index: u16,
    pub(crate) use_site: u32,
    pub(crate) site_cp: u16,
    pub(crate) implementation_kind: u8,
    pub(crate) projection: std::sync::Arc<LambdaHelperProjectionSource>,
    #[cfg(any(test, feature = "test-support"))]
    observation: crate::observation::Token,
}

impl ClassSourceLambdaHelperCandidate {
    /// Whether one physical member of `owner` is this candidate's own companion declaration.
    ///
    /// `owner` is the class whose `declaring_class_attributes` are the header's own class's
    /// attribute shells. The member must state the same owner, name and descriptor as the handle
    /// the bootstrap row states; a `Code` attribute; private and synthetic; and the staticness the
    /// handle kind states — a static declaration for kind 6, a non-static one for the
    /// captured-receiver kinds 5 and 7. Any other kind owns nothing.
    ///
    /// A kind 5 companion is narrowed further: its declaring class states no `NestHost` and no
    /// `NestMembers` shell. A nestmate may call a private member of this class under its physical
    /// name (JVMS 5.4.4), and this class's own `this` proves nothing about such an inbound use, so
    /// the omitted or renamed declaration is admitted only where no nest can hold one. The kind
    /// 6 and 7 decisions do not read the class attributes.
    pub fn owns_declaration(
        &self,
        owner: &JvmBytes,
        header: &MemberHeader,
        declaring_class_attributes: &[AttributeShell],
    ) -> bool {
        use crate::facts::{ACC_PRIVATE, ACC_STATIC, ACC_SYNTHETIC};
        use crate::lambda::{REF_INVOKE_SPECIAL, REF_INVOKE_STATIC, REF_INVOKE_VIRTUAL};
        if owner != &self.helper_owner
            || header.name.raw() != &self.helper.name
            || header.descriptor.raw() != &self.helper.descriptor
            || !header
                .attributes
                .iter()
                .any(|shell| shell.name.raw().0.as_slice() == b"Code")
            || header.access_flags & (ACC_PRIVATE | ACC_SYNTHETIC) != (ACC_PRIVATE | ACC_SYNTHETIC)
        {
            return false;
        }
        match self.implementation_kind {
            REF_INVOKE_STATIC => header.access_flags & ACC_STATIC != 0,
            REF_INVOKE_SPECIAL => header.access_flags & ACC_STATIC == 0,
            REF_INVOKE_VIRTUAL => {
                header.access_flags & ACC_STATIC == 0
                    && !declaring_class_attributes.iter().any(|shell| {
                        matches!(shell.name.raw().0.as_slice(), b"NestHost" | b"NestMembers")
                    })
            }
            _ => false,
        }
    }

    /// The source alias shared by this candidate's helper declaration and proved direct calls.
    pub fn companion_alias_name(&self) -> String {
        let (declared_name, _) = crate::names::method_declaration_name(&self.helper.name);
        format!("{declared_name}$jarde")
    }

    /// Renames ordinary calls only when their retained AST and every physical target belong to
    /// this candidate's class and companion identity.
    pub(crate) fn project_direct_invoke_aliases(
        &self,
        ast: &ClassSourceMethodAst,
        keys: &[ClassSourceInvokeKey],
        budget: &mut Budget,
    ) -> Result<Option<ClassSourceMethodAst>, StopReason> {
        if ast.projection.member.owner != self.member.owner
            || keys.iter().any(|key| {
                key.target.raw_owner() != &self.helper_owner
                    || key.target.raw_name() != &self.helper.name
                    || key.target.raw_descriptor() != &self.helper.descriptor
            })
        {
            return Ok(None);
        }
        let alias = self.companion_alias_name();
        let aliases: Vec<_> = keys
            .iter()
            .cloned()
            .map(|key| (key, alias.clone()))
            .collect();
        project_class_source_invoke_aliases(ast, &aliases, budget)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LambdaHelperProjectionSource {
    pub(crate) program: crate::build::Program,
    pub(crate) facts: crate::facts::RecoveryFacts,
    pub(crate) declaration: Option<crate::declaration::Declaration>,
    /// The staging request's `RecoveryRequest.declared_types_cause`, so the re-emission repeats
    /// the envelope's declared-types comment line from the same value the commit wrote.
    pub(crate) declared_types_cause: Option<DeclaredTypesCause>,
    pub(crate) member: jarde_reader::model::PhysicalMethodId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArrayConstructorProjectionSite {
    pub(crate) use_site: u32,
    pub(crate) site_cp: u16,
    pub(crate) array_type: String,
    pub(crate) target_type: String,
    pub(crate) helper_name: jarde_reader::model::JvmBytes,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArrayConstructorProjectionSource {
    pub(crate) program: crate::build::Program,
    /// The same-run Methodref bound to this program's final top-level return call.
    return_call: Option<crate::facts::CallTarget>,
    pub(crate) facts: crate::facts::RecoveryFacts,
    pub(crate) declaration: Option<crate::declaration::Declaration>,
    /// The staging request's `RecoveryRequest.declared_types_cause`, so the re-emission repeats
    /// the envelope's declared-types comment line from the same value the commit wrote.
    pub(crate) declared_types_cause: Option<DeclaredTypesCause>,
    pub(crate) member: jarde_reader::model::PhysicalMethodId,
    /// The one later top-level write this body may project (design 2.3d.2b): the statement
    /// positions, in this program's top-level sequence, of the `Declare` carrying an initialiser
    /// and of the `Assign` whose whole value is the site's lambda. Method recovery binds both
    /// writes to one physical variable; the target type stays the declaration's own.
    pub(crate) later_assignment: Option<ArrayConstructorLaterAssignment>,
}

/// Positions of a declaration and of the later write of the same local, in top-level statement
/// order. Indices address the retained program this projection owns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ArrayConstructorLaterAssignment {
    pub(crate) declaration: usize,
    pub(crate) assignment: usize,
}

/// The physical local store a statement's own direct origin is, and the variable this run bound
/// that write to. A statement anchored anywhere but at a real store of this body states none.
fn direct_store_variable(
    stmt: &crate::ast::Stmt,
    member: &PhysicalMethodId,
    operations: &Operations,
    reuse: &crate::reuse::Plan,
) -> Option<crate::names::LocalVariable> {
    let origin = stmt.origin.primary();
    if origin.provenance() != crate::source_map::Provenance::Direct
        || !class_source_origin_belongs_to_method(origin, member)
    {
        return None;
    }
    let bci = origin.bci();
    let Operation::Store { slot } = operations.get(bci)? else {
        return None;
    };
    reuse.variable_at(*slot, bci)
}

/// The single top-level `Assign` whose whole value is the lambda created at `use_site`/`site_cp`,
/// bound through both statements' own stores to the one `LocalVariable` an earlier top-level
/// `Declare` with an initialiser wrote under the same emitted name.
///
/// Slot, name or the value's own type never stand in for this binding: each write is placed by
/// the same-run reuse plan at its own BCI, so a slot two variables share refuses. Two matching
/// assignments, no declaration, or several declarations state none. Each statement the two
/// scans visit is charged and polled like every other item this body reads.
#[derive(Clone, Copy)]
struct LaterAssignmentContext<'a> {
    operations: &'a Operations,
    reuse: &'a crate::reuse::Plan,
    names: &'a NameTable,
}

fn array_constructor_later_assignment(
    program: &build::Program,
    member: &PhysicalMethodId,
    ctx: LaterAssignmentContext<'_>,
    use_site: u32,
    site_cp: u16,
    budget: &mut Budget,
) -> Result<Option<ArrayConstructorLaterAssignment>, StopReason> {
    let LaterAssignmentContext {
        operations,
        reuse,
        names,
    } = ctx;
    use crate::ast::{ExprKind, StmtKind};
    let mut assignment = None;
    for (index, stmt) in program.stmts.iter().enumerate() {
        crate::stop::poll(budget, Some(use_site))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(use_site),
        )?;
        if matches!(&stmt.kind, StmtKind::Assign { value, .. }
            if matches!(value.kind, ExprKind::Lambda { .. })
                && value.origin.primary().bci() == use_site
                && value.origin.primary().cp() == Some(site_cp))
            && assignment.replace(index).is_some()
        {
            return Ok(None);
        }
    }
    let Some(assignment) = assignment else {
        return Ok(None);
    };
    let Some(assign) = program.stmts.get(assignment) else {
        return Ok(None);
    };
    let StmtKind::Assign {
        name: assign_name, ..
    } = &assign.kind
    else {
        return Ok(None);
    };
    let Some(variable) = direct_store_variable(assign, member, operations, reuse) else {
        return Ok(None);
    };
    if names.text(variable) != Some(assign_name.as_str()) {
        return Ok(None);
    }
    let at = assign.origin.primary().bci();
    let mut declaration = None;
    for (index, stmt) in program.stmts[..assignment].iter().enumerate() {
        crate::stop::poll(budget, Some(at))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(at),
        )?;
        // The declaration's own store is a different instruction of this body, before the
        // write's: one store lowers to one statement, so an equal BCI is never a second
        // source, and a store after the write does not initialise what the write overwrites.
        if matches!(&stmt.kind, StmtKind::Declare { name, value: Some(_), .. } if name == assign_name)
            && stmt.origin.primary().bci() < at
            && direct_store_variable(stmt, member, operations, reuse) == Some(variable)
            && declaration.replace(index).is_some()
        {
            return Ok(None);
        }
    }
    Ok(
        declaration.map(|declaration| ArrayConstructorLaterAssignment {
            declaration,
            assignment,
        }),
    )
}

impl ClassSourceMethodAstSource {
    pub(crate) fn source_names(&self) -> crate::names::SourceClassNames<'_> {
        self.declaring_class
            .as_ref()
            .map(crate::facts::DeclaringClass::source_names)
            .unwrap_or_default()
    }
}

fn anonymous_direct_double_parameter_slot(
    ssa: &SsaTable,
    producer_bci: u32,
    consumer_bci: u32,
) -> Option<u16> {
    let loads: Vec<_> = ssa
        .blocks()
        .iter()
        .flat_map(|block| block.instructions())
        .filter(|instruction| instruction.bci() == producer_bci)
        .collect();
    let [load] = loads.as_slice() else {
        return None;
    };
    if !matches!(load.opcode(), 0x18 | 0x26..=0x29) || load.reads().len() != 1 {
        return None;
    }
    let Slot::Local(slot) = load.reads()[0].0 else {
        return None;
    };
    let [(_, value)] = load.writes() else {
        return None;
    };
    if !matches!(ssa.value(*value).def(), Definition::Instruction { bci, .. } if *bci == producer_bci)
        || !matches!(ssa.value(load.reads()[0].1).def(), Definition::Entry { slot: Slot::Local(entry_slot), .. } if *entry_slot == slot)
        || ssa.value(*value).uses().len() != 1
        || ssa.value(*value).uses()[0].bci() != Some(consumer_bci)
    {
        return None;
    }
    Some(slot)
}

/// A narrow class-source target selected from a proved method Signature and a complete direct
/// return Code shape. The site is still checked against the same-run bootstrap and AST.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct FunctionalTargetInput {
    pub(crate) kind: TypedFunctionalKind,
    pub(crate) use_site: u32,
    pub(crate) site_cp: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) enum TypedFunctionalKind {
    FunctionStringInteger,
    SupplierString,
}

/// One proved `this.field = parameter` operation in a generic constructor body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GenericConstructorFieldWrite {
    pub(crate) bci: u32,
    pub(crate) owner: JvmBytes,
    pub(crate) name: JvmBytes,
    pub(crate) descriptor: JvmBytes,
    pub(crate) parameter_slot: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum GenericReturnValue {
    /// The body is exactly one effect-free `return;` instruction.
    EmptyVoid,
    /// A complete void body whose parameter locals are never reassigned. This is used only as
    /// same-run evidence for a source-level generic parameter projection: the body
    /// remains typed from its physical descriptor while the declaration may name a subtype
    /// variable with the same proved erasure. Slots in this list are physical parameter starts
    /// that neither the SSA instruction reads nor the effects census says the body reads.
    CompleteBody {
        /// Exact physical result type; `None` means void.
        result_type: Option<crate::ast::Type>,
        unread_parameter_slots: Vec<u16>,
        /// Every physical instruction BCI at which an unchanged parameter local is read.
        /// Class-source must account for each occurrence, including duplicate reads.
        parameter_read_bcis: Vec<(u16, u32)>,
        /// Direct parameter loads whose same-run SSA value has exactly one use as an invoke
        /// receiver. These remain physical facts until class-source joins them with the retained
        /// AST call and a closed platform contract.
        parameter_receiver_calls: Vec<GenericVoidParameterReceiverCall>,
    },
    /// The body is exactly an effect-free `aconst_null; areturn` sequence.
    NullLiteral,
    Parameter(u16),
    Conditional {
        test: u16,
        when_true: u16,
        when_false: u16,
    },
    /// The method returns the same-run verified member creation, whose enclosing value is a
    /// parameter slot. The complete selected target is carried to class-source projection.
    MemberCreation {
        target: Box<MemberInnerTargetInput>,
        qualifier_slot: u16,
    },
    /// Same-run direct creation of the selected static member type.
    StaticMemberCreation {
        target: Box<StaticMemberTargetInput>,
        allocation_bci: u32,
        copy_bci: u32,
        constructor_bci: u32,
    },
    /// A complete single-return array creation proved from this body's AST, Code and SSA.
    /// `array_type` is the actual Java spelling of the erased array type, not a descriptor.
    ArrayCreation {
        array_type: String,
        allocation_bci: u32,
        return_bci: u32,
    },
    /// Exact same-run direct LambdaMetafactory return, including its physical site.
    TypedFunctional {
        target: FunctionalTargetInput,
    },
}

/// Same-run physical edge from an unchanged formal local through one direct load to one invoke
/// receiver. It is deliberately not a source type or generic substitution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GenericVoidParameterReceiverCall {
    pub parameter_slot: u16,
    pub load_bci: u32,
    pub call_bci: u32,
}

/// Emits one proven class-initializer RHS as a field initializer fragment for the class-source
/// adapter. This is a narrow handoff to the existing expression formatter, not a second printer.
pub(crate) fn emit_class_initializer_value(
    value: &crate::ast::Expr,
    member: &PhysicalMethodId,
    source_names: crate::names::SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<String, StopReason> {
    emit_initializer_value(value, member, source_names, budget)
}

/// Emits only statement nodes selected by a completed enum suffix certificate.
pub(crate) fn emit_class_enum_initializer_statements(
    statements: &[crate::ast::Stmt],
    member: &PhysicalMethodId,
    source_names: crate::names::SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<String, StopReason> {
    crate::emit::emit_class_source_statements(statements, member, source_names, 2, budget)
}

/// Re-emits the two user statements of a proved enum terminal constructor after mapping the
/// physical enum parameter slot back to the sole source parameter `arg0`.
///
/// The caller has already proved the corresponding Code locals and Fieldref/Methodref identities;
/// this handoff only binds the captured AST origins to the fixed statement sequence and delegates
/// spelling to the existing statement emitter.
pub(crate) fn emit_class_enum_constructor_body(
    candidate: &ClassEnumConstructorCandidates,
    member: &PhysicalMethodId,
    source_names: crate::names::SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<Option<String>, StopReason> {
    use crate::ast::{AssignOp, ConstructorTarget, ExprKind, Stmt, StmtKind};
    use crate::report::ClassEnumConstructorStepKind as StepKind;

    if candidate.member.as_ref() != Some(member)
        || !candidate.complete
        || candidate.has_exception_handlers
        || candidate.steps.len() != 4
    {
        return Ok(None);
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        4,
        Some(3),
    )?;
    let [super_step, helper_step, field_step, return_step] = candidate.steps.as_slice() else {
        return Ok(None);
    };
    if [super_step, helper_step, field_step, return_step]
        .iter()
        .zip([3, 7, 12, 15])
        .enumerate()
        .any(|(order, (step, bci))| {
            step.order != order || step.bci != bci || step.source.primary().bci() != bci
        })
    {
        return Ok(None);
    }
    if !matches!(
        &super_step.kind,
        StepKind::ConstructorCall {
            target: ConstructorTarget::Super,
            args
        } if args.len() == 2
    ) || !matches!(&return_step.kind, StepKind::Return { value: None })
    {
        return Ok(None);
    }
    let StepKind::Expression(helper_expression) = &helper_step.kind else {
        return Ok(None);
    };
    let mut helper_expression = helper_expression.clone();
    let ExprKind::Call { args, .. } = &mut helper_expression.kind else {
        return Ok(None);
    };
    let [helper_argument] = args.as_mut_slice() else {
        return Ok(None);
    };
    if helper_expression.origin.primary().bci() != 7 || helper_argument.origin.primary().bci() != 6
    {
        return Ok(None);
    }
    let ExprKind::Local(local) = &mut helper_argument.kind else {
        return Ok(None);
    };
    *local = "arg0".to_owned();

    let StepKind::FieldWrite {
        field: Some(field),
        spelled_name,
        receiver: Some(receiver),
        op: AssignOp::Assign,
        value,
    } = &field_step.kind
    else {
        return Ok(None);
    };
    if field.bci != 12
        || field.is_static
        || receiver.origin.primary().bci() != 10
        || value.origin.primary().bci() != 11
    {
        return Ok(None);
    }
    let mut receiver = receiver.clone();
    let ExprKind::Local(local) = &mut receiver.kind else {
        return Ok(None);
    };
    *local = "this".to_owned();

    let mut value = value.clone();
    let ExprKind::Local(local) = &mut value.kind else {
        return Ok(None);
    };
    *local = "arg0".to_owned();

    let statements = [
        Stmt::new(
            StmtKind::Expr(helper_expression),
            helper_step.source.clone(),
        ),
        Stmt::new(
            StmtKind::FieldAssign {
                receiver: Some(receiver),
                name: spelled_name.clone(),
                op: AssignOp::Assign,
                value: *value,
            },
            field_step.source.clone(),
        ),
    ];
    crate::emit::emit_class_enum_constructor_statements(&statements, member, source_names, budget)
        .map(Some)
}

pub(crate) type EmittedEnumSwitchGroup = (crate::emit::Emitted, Option<(SourceMap, Materialized)>);

/// Re-emits one same-run method AST after replacing every independently proved enum switch site.
pub(crate) fn emit_class_source_enum_switch_group(
    candidates: &[(
        &ClassSourceEnumSwitchCandidate,
        &std::collections::BTreeMap<i64, String>,
    )],
    source_map_publication: Option<SegmentPublication>,
    budget: &mut Budget,
) -> Result<Option<EmittedEnumSwitchGroup>, crate::stop::StopReason> {
    use crate::ast::{ExprKind, StmtKind};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    let Some((first, _)) = candidates.first() else {
        return Ok(None);
    };
    let Some(source) = first.projection.as_ref() else {
        return Ok(None);
    };
    let mut targets = BTreeMap::new();
    for (candidate, labels) in candidates {
        let Some(candidate_source) = candidate.projection.as_ref() else {
            return Ok(None);
        };
        if candidate.member != first.member
            || !Arc::ptr_eq(source, candidate_source)
            || targets.insert(candidate.switch_bci, *labels).is_some()
        {
            return Ok(None);
        }
    }

    fn visit(
        statements: &mut [crate::ast::Stmt],
        targets: &BTreeMap<u32, &std::collections::BTreeMap<i64, String>>,
        matched: &mut BTreeSet<u32>,
        budget: &mut Budget,
    ) -> Result<bool, crate::stop::StopReason> {
        for statement in statements {
            match &mut statement.kind {
                StmtKind::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    if !visit(then_body, targets, matched, budget)?
                        || !visit(else_body, targets, matched, budget)?
                    {
                        return Ok(false);
                    }
                }
                StmtKind::While { body, .. }
                | StmtKind::For { body, .. }
                | StmtKind::DoWhile { body, .. }
                | StmtKind::Synchronized { body, .. } => {
                    if !visit(body, targets, matched, budget)? {
                        return Ok(false);
                    }
                }
                StmtKind::Try {
                    body,
                    catches,
                    finally_body,
                    ..
                } => {
                    if !visit(body, targets, matched, budget)? {
                        return Ok(false);
                    }
                    for catch in catches {
                        if !visit(&mut catch.body, targets, matched, budget)? {
                            return Ok(false);
                        }
                    }
                    if let Some(finally_body) = finally_body
                        && !visit(finally_body, targets, matched, budget)?
                    {
                        return Ok(false);
                    }
                }
                StmtKind::Switch { value, arms } => {
                    let bci = statement.origin.primary().bci();
                    if let Some(labels) = targets.get(&bci) {
                        if !matched.insert(bci) {
                            return Ok(false);
                        }
                        crate::stop::poll(budget, Some(bci))?;
                        let receiver = match &value.kind {
                            ExprKind::Index { index, .. } => match &index.kind {
                                ExprKind::Call {
                                    receiver: Some(receiver),
                                    name,
                                    args,
                                } if name == "ordinal" && args.is_empty() => {
                                    Some((**receiver).clone())
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        let Some(receiver) = receiver else {
                            return Ok(false);
                        };
                        for arm in arms.iter_mut() {
                            let mut projected = Vec::with_capacity(arm.keys.len());
                            for key in &arm.keys {
                                let Some(label) = labels.get(key) else {
                                    return Ok(false);
                                };
                                projected.push(label.clone());
                            }
                            arm.labels = Some(crate::ast::SwitchLabels::Enum(projected));
                        }
                        *value = receiver;
                    }
                    for arm in arms.iter_mut() {
                        if !visit(&mut arm.body, targets, matched, budget)? {
                            return Ok(false);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(true)
    }

    let mut program = source.program.clone();
    let mut matched = BTreeSet::new();
    if !visit(&mut program.stmts, &targets, &mut matched, budget)? || matched.len() != targets.len()
    {
        return Ok(None);
    }
    let emitted = emit_for_projection(
        &program.stmts,
        &source.facts,
        source.declaration.as_ref(),
        source.member.as_ref(),
        &source.projection_needles,
        source.declared_types_cause,
        budget,
    )?;
    let replayed_source_map = if let Some(publication) = source_map_publication {
        let mut phase = EvidencePhase::new();
        let (map, reached) = emit_source_map(
            &program.stmts,
            &source.facts,
            source.declaration.as_ref(),
            source.member.as_ref(),
            publication,
            &emitted,
            source.declared_types_cause,
            &mut phase,
            budget,
        )?;
        if phase.stopped() {
            return Err(phase.reason());
        }
        Some((map, reached))
    } else {
        None
    };
    Ok(Some((emitted, replayed_source_map)))
}

/// Whether the final erased method declaration can receive the proved array reference at its
/// `return` sites. The candidate owns the same physical member selected by the class assembler.
fn array_target_declaration_matches(
    candidate: &ClassSourceArrayConstructorCandidate,
    declaration: Option<&str>,
) -> bool {
    let (Some(declaration), Some(method_name)) = (
        declaration,
        crate::names::source_method_name(&candidate.member.name),
    ) else {
        return false;
    };
    if declaration.contains('<') || declaration.contains('>') {
        return false;
    }
    let Some(header) = declaration.split('(').next() else {
        return false;
    };
    let Some((return_prefix, _)) = header.rsplit_once(method_name.as_str()) else {
        return false;
    };
    let Some(spelled_type) = return_prefix.split_whitespace().last() else {
        return false;
    };
    let Some((_, Some(crate::ast::Type::Reference(return_type)))) =
        crate::lambda::parse_method_bytes(&candidate.member.descriptor.0)
    else {
        return false;
    };
    candidate.sites.iter().all(|site| {
        let target_simple = site
            .target_type
            .rsplit('.')
            .next()
            .unwrap_or(&site.target_type);
        return_type == site.target_type
            && (spelled_type == site.target_type || spelled_type == target_simple)
    })
}

/// Joins only the final return call to the Methodref decoded from this body's Code and pool.
fn array_constructor_return_call<'a>(
    program: &build::Program,
    code: &jarde_reader::classfile::MethodCodeFacts,
    operations: &'a Operations,
    declaration: &jarde_jvm::method_ir::MethodDeclaration,
) -> Option<&'a crate::facts::CallTarget> {
    if program.array_constructor_sites.len() != 1 {
        return None;
    }
    let call = direct_return_expression(program.stmts.last()?)?;
    let ExprKind::Call {
        receiver: None,
        name,
        ..
    } = &call.kind
    else {
        return None;
    };
    let origin = call.origin.primary();
    let bci = origin.bci();
    let cp = origin.cp()?;
    let index = code
        .instructions
        .binary_search_by_key(&bci, |raw| raw.bci)
        .ok()?;
    let raw = &code.instructions[index];
    let Operation::Invoke(target) = operations.get(bci)? else {
        return None;
    };
    (raw.opcode == 0xb8
        && raw.constant_pool_index == Some(cp)
        && origin.provenance() == crate::source_map::Provenance::Direct
        && class_source_origin_belongs_to_method(origin, declaration.identity())
        && !target.is_interface_reference()
        && target.raw_owner() == declaration.class_name()
        && crate::names::source_method_name(target.raw_name()).as_ref() == Some(name))
    .then_some(target)
}

/// The expression returned directly by this statement.
fn direct_return_expression(stmt: &crate::ast::Stmt) -> Option<&crate::ast::Expr> {
    match &stmt.kind {
        crate::ast::StmtKind::Return {
            value: Some(expression),
        } => Some(expression),
        _ => None,
    }
}

/// Whether `expression` is the lambda created at exactly `site`, forwarding its single parameter
/// to the helper. A forwarding call is a fact about the lambda's one expression; a block body
/// states none.
fn exact_forwarding_site(
    expression: &crate::ast::Expr,
    site: &ArrayConstructorProjectionSite,
    helper_owner: &str,
    helper_name: &str,
) -> bool {
    let crate::ast::ExprKind::Lambda { params, body } = &expression.kind else {
        return false;
    };
    let Some(body) = body.expression() else {
        return false;
    };
    lambda_at_site(expression, site)
        && params.len() == 1
        && matches!(
            &body.kind,
            crate::ast::ExprKind::Call {
                receiver: Some(receiver),
                name,
                args,
            } if args.len() == 1
            && name == helper_name
                && matches!(&receiver.kind, crate::ast::ExprKind::Path(owner) if owner == helper_owner)
                && matches!(
                    (params.first(), args.first().map(|argument| &argument.kind)),
                    (Some(parameter), Some(crate::ast::ExprKind::Local(argument)))
                        if &parameter.name == argument
                )
        )
}

/// Whether `expression` is the lambda created at exactly `site`, whatever position consumes it.
fn lambda_at_site(expression: &crate::ast::Expr, site: &ArrayConstructorProjectionSite) -> bool {
    expression.origin.primary().bci() == site.use_site
        && expression.origin.primary().cp() == Some(site.site_cp)
}

/// The consuming declaration or cast spells exactly the site's erased functional interface.
/// A nested name is re-spelled by the emitter and is not trusted here.
fn declared_array_target_matches(
    ty: &crate::ast::Type,
    source_type_name: Option<&str>,
    site: &ArrayConstructorProjectionSite,
) -> bool {
    matches!(ty, crate::ast::Type::Reference(name) if name == &site.target_type)
        && source_type_name.is_none_or(|source| source == site.target_type)
        && !site.target_type.contains(['$', '<', '>'])
}

/// Re-emits the same-run typed body after replacing only the array-constructor sites selected by
/// the class-wide proof. The AST, not previously rendered text, is the input to this projection.
///
/// Every site binds to exactly one allowed consumer of one lambda created at that site:
/// - a direct `return` of one lambda: the body's single top-level `return` (one site), or the one
///   `return` of each arm of the body's single top-level `if/else` (two sites), the final method
///   declaration being the target type;
/// - one site's lambda as the whole initialiser of a top-level local declaration of its target; or
/// - one site's lambda as the whole value of a top-level assignment to the local an earlier
///   top-level declaration of the target initialised (the write's binding is proved at recovery);
/// - one site's lambda as the whole operand of a target-typed argument cast in the final
///   top-level return of an ordinary same-class static call.
///
/// A missing, duplicated or differently shaped site refuses the whole method; the condition and
/// the statement anchors stay as the recovery wrote them.
pub(crate) fn emit_class_source_array_constructors(
    candidate: &ClassSourceArrayConstructorCandidate,
    declaration: Option<&str>,
    budget: &mut Budget,
) -> Result<Option<String>, crate::stop::StopReason> {
    use crate::ast::StmtKind;
    let source = &candidate.projection;
    let helper_owner = crate::names::source_class_name(&candidate.helper_owner);
    let helper_name = crate::names::source_method_name(&candidate.helper.name);
    let (Some(helper_owner), Some(helper_name)) = (helper_owner, helper_name) else {
        return Ok(None);
    };
    let returns = source.return_call.is_none()
        && source.program.stmts.len() == 1
        && matches!(
            (&source.program.stmts[0].kind, candidate.sites.len()),
            (StmtKind::Return { .. }, 1) | (StmtKind::If { .. }, 2)
        );
    if !returns {
        return emit_single_array_constructor_operand(
            candidate,
            &helper_owner,
            &helper_name,
            budget,
        );
    }
    if !array_target_declaration_matches(candidate, declaration) {
        return Ok(None);
    }
    let arms: Vec<&[crate::ast::Stmt]> =
        match (&source.program.stmts[0].kind, candidate.sites.len()) {
            (StmtKind::Return { .. }, 1) => vec![source.program.stmts.as_slice()],
            (
                StmtKind::If {
                    then_body,
                    else_body,
                    ..
                },
                2,
            ) => vec![then_body.as_slice(), else_body.as_slice()],
            _ => return Ok(None),
        };
    // Each site names exactly one arm's return, and each arm is named by exactly one site.
    let mut arm_of_site = vec![usize::MAX; candidate.sites.len()];
    for (site_index, site) in candidate.sites.iter().enumerate() {
        let mut named = None;
        for (arm_index, arm) in arms.iter().enumerate() {
            let named_here = arm.len() == 1
                && direct_return_expression(&arm[0]).is_some_and(|expression| {
                    exact_forwarding_site(expression, site, &helper_owner, &helper_name)
                });
            if named_here && named.replace(arm_index).is_some() {
                return Ok(None);
            }
        }
        let Some(arm_index) = named else {
            return Ok(None);
        };
        if arm_of_site[..site_index].contains(&arm_index) {
            return Ok(None);
        }
        arm_of_site[site_index] = arm_index;
    }
    // The two-arm proof and clone cover the whole branch condition too: the second arm's real
    // node bill is the retained AST's own, charged as every other class-source re-emission is.
    let two_arms = arms.len() == 2;
    let work = 7_u64
        .saturating_add(
            u64::try_from(source.program.array_constructor_sites.len()).unwrap_or(u64::MAX),
        )
        .saturating_add(u64::try_from(source.program.lambdas.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(source.program.lambda_refusals.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(source.program.accessors.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(source.program.accessor_refusals.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(source.program.field_increments.len()).unwrap_or(u64::MAX));
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        work,
        Some(candidate.sites[0].use_site),
    )?;
    if two_arms {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            program_node_count(&source.program),
            Some(candidate.sites[1].use_site),
        )?;
    }
    let mut program = source.program.clone();
    let mut arms: Vec<&mut [crate::ast::Stmt]> = match &mut program.stmts[0].kind {
        StmtKind::Return { .. } => vec![program.stmts.as_mut_slice()],
        StmtKind::If {
            then_body,
            else_body,
            ..
        } => vec![then_body.as_mut_slice(), else_body.as_mut_slice()],
        _ => return Ok(None),
    };
    for (site, arm_index) in candidate.sites.iter().zip(arm_of_site) {
        let Some(expression) = arms[arm_index]
            .first_mut()
            .and_then(direct_return_expression_mut)
        else {
            return Ok(None);
        };
        expression.kind = array_constructor_reference(site, expression.origin.clone());
    }
    let emitted = emit_for_projection(
        &program.stmts,
        &source.facts,
        source.declaration.as_ref(),
        Some(&source.member),
        &[],
        source.declared_types_cause,
        budget,
    )?;
    Ok(Some(emitted.text))
}

/// The argument must carry the exact cast inserted by `cast_argument`: the producer's
/// primary and derived prefix, followed by the consuming call's derived anchor.
fn array_constructor_argument_index(
    source: &ArrayConstructorProjectionSource,
    site: &ArrayConstructorProjectionSite,
    helper_owner: &str,
    helper_name: &str,
) -> Option<usize> {
    let target = source.return_call.as_ref()?;
    let call = direct_return_expression(source.program.stmts.last()?)?;
    let ExprKind::Call { args, .. } = &call.kind else {
        return None;
    };
    let bci = call.origin.primary().bci();
    let index = args.iter().position(|argument| {
        let ExprKind::Cast {
            ty,
            source_type_name,
            value,
        } = &argument.kind
        else {
            return false;
        };
        let Some((anchor, prefix)) = argument.origin.derived().split_last() else {
            return false;
        };
        declared_array_target_matches(ty, source_type_name.as_deref(), site)
            && argument.presented.as_ref() == Some(ty)
            && argument.origin.primary() == value.origin.primary()
            && class_source_origin_belongs_to_method(value.origin.primary(), &source.member)
            && prefix == value.origin.derived()
            && *anchor == crate::source_map::Origin::derived(bci)
            && exact_forwarding_site(value, site, helper_owner, helper_name)
    })?;
    if class_source_descriptor_reference_parameter(&target.raw_descriptor().0, index).as_ref()
        != Some(&site.target_type)
    {
        return None;
    }
    Some(index)
}

/// Whether the retained declaration and assignment at `later`'s positions are still the shape
/// recovery bound: the declaration spells the site's target and carries an initialiser, and the
/// assignment's whole value forwards its one parameter to the helper at exactly this site.
fn later_assignment_operand(
    stmts: &[crate::ast::Stmt],
    later: ArrayConstructorLaterAssignment,
    site: &ArrayConstructorProjectionSite,
    helper_owner: &str,
    helper_name: &str,
) -> Option<(usize, usize)> {
    use crate::ast::StmtKind;
    let (
        StmtKind::Declare {
            ty,
            source_type_name,
            name: declared,
            value: Some(_),
            ..
        },
        StmtKind::Assign {
            name: assigned,
            value,
        },
    ) = (
        &stmts.get(later.declaration)?.kind,
        &stmts.get(later.assignment)?.kind,
    )
    else {
        return None;
    };
    (later.declaration < later.assignment
        && declared == assigned
        && declared_array_target_matches(ty, source_type_name.as_deref(), site)
        && exact_forwarding_site(value, site, helper_owner, helper_name))
    .then_some((later.declaration, later.assignment))
}

/// Replaces the single operand in its original declaration or final call argument.
fn emit_single_array_constructor_operand(
    candidate: &ClassSourceArrayConstructorCandidate,
    helper_owner: &str,
    helper_name: &str,
    budget: &mut Budget,
) -> Result<Option<String>, crate::stop::StopReason> {
    use crate::ast::StmtKind;
    let source = &candidate.projection;
    let [site] = candidate.sites.as_slice() else {
        return Ok(None);
    };
    // The scan of the top-level statements and the copy of the whole tree are one bill, on the
    // complete tree exactly as every other class-source AST is; a refusal pays it too.
    let first_bci = source
        .program
        .stmts
        .first()
        .map(|stmt| stmt.origin.primary().bci());
    crate::stop::poll(budget, first_bci)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        program_node_count(&source.program),
        first_bci,
    )?;
    // Each accepted position consumes the only occurrence of this physical lambda in the tree.
    let mut occurrences = 0usize;
    for_each_statement_expression(&source.program.stmts, &mut |expression| {
        if matches!(expression.kind, ExprKind::Lambda { .. }) && lambda_at_site(expression, site) {
            occurrences += 1;
        }
    });
    if occurrences != 1 {
        return Ok(None);
    }
    let declared_at = source.program.stmts.iter().position(|stmt| {
        matches!(&stmt.kind, StmtKind::Declare { ty, source_type_name, value: Some(expression), .. }
            if declared_array_target_matches(ty, source_type_name.as_deref(), site)
                && exact_forwarding_site(expression, site, helper_owner, helper_name))
    });
    enum Operand {
        Initializer(usize),
        Assignment(usize),
        Argument(usize),
    }
    let operand = match declared_at {
        Some(index) => Operand::Initializer(index),
        None => match source.later_assignment.filter(|later| {
            later_assignment_operand(
                &source.program.stmts,
                *later,
                site,
                helper_owner,
                helper_name,
            )
            .is_some()
        }) {
            Some(ArrayConstructorLaterAssignment { assignment, .. }) => {
                Operand::Assignment(assignment)
            }
            None => match array_constructor_argument_index(source, site, helper_owner, helper_name)
            {
                Some(index) => Operand::Argument(index),
                None => return Ok(None),
            },
        },
    };
    let mut program = source.program.clone();
    let expression = match operand {
        Operand::Initializer(index) => {
            direct_declaration_lambda_mut(&mut program.stmts[index], site)
        }
        Operand::Assignment(assignment) => match &mut program.stmts[assignment].kind {
            StmtKind::Assign { value, .. } => Some(value),
            _ => None,
        },
        Operand::Argument(index) => {
            let Some(Expr {
                kind: ExprKind::Call { args, .. },
                ..
            }) = program
                .stmts
                .last_mut()
                .and_then(direct_return_expression_mut)
            else {
                return Ok(None);
            };
            match &mut args[index].kind {
                ExprKind::Cast { value, .. } => Some(value.as_mut()),
                _ => None,
            }
        }
    };
    let Some(expression) = expression else {
        return Ok(None);
    };
    expression.kind = array_constructor_reference(site, expression.origin.clone());
    let emitted = emit_for_projection(
        &program.stmts,
        &source.facts,
        source.declaration.as_ref(),
        Some(&source.member),
        &[],
        source.declared_types_cause,
        budget,
    )?;
    Ok(Some(emitted.text))
}

/// The `T[]::new` expression a proved site's lambda is replaced with, anchored at the site's own
/// instruction.
fn array_constructor_reference(
    site: &ArrayConstructorProjectionSite,
    origin: crate::source_map::OriginSet,
) -> crate::ast::ExprKind {
    crate::ast::ExprKind::MethodReference {
        qualifier: Box::new(crate::ast::Expr::new(
            crate::ast::ExprKind::Path(site.array_type.clone()),
            origin,
        )),
        name: "new".to_owned(),
    }
}

/// The initialiser of a declaration this projection owns, when it is the lambda created at `site`.
fn direct_declaration_lambda_mut<'a>(
    stmt: &'a mut crate::ast::Stmt,
    site: &ArrayConstructorProjectionSite,
) -> Option<&'a mut crate::ast::Expr> {
    match &mut stmt.kind {
        crate::ast::StmtKind::Declare {
            value: Some(expression),
            ..
        } if lambda_at_site(expression, site) => Some(expression),
        _ => None,
    }
}

/// [`direct_return_expression`] for a program this projection owns.
fn direct_return_expression_mut(stmt: &mut crate::ast::Stmt) -> Option<&mut crate::ast::Expr> {
    match &mut stmt.kind {
        crate::ast::StmtKind::Return {
            value: Some(expression),
        } => Some(expression),
        _ => None,
    }
}

/// The presentation name of every descriptor parameter slot of one retained class-source AST,
/// in descriptor order. `None` entries are slots without one unambiguous whole-slot name.
pub(crate) fn class_source_parameter_names(ast: &ClassSourceMethodAst) -> Vec<Option<String>> {
    ast.projection.parameter_names.clone()
}

/// One caller-member site edit the class-source lambda-body channel decided (change
/// `recover-lambda-inline-bodies`).
///
/// Every edit is located by the site it applies to — the `invokedynamic` instruction's own BCI and
/// constant-pool entry — so a member with several lambda sites takes all of its edits in one
/// re-emission and no edit can attach itself to a site it was not proved from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ClassSourceLambdaSiteEdit {
    /// The companion's proved body, substituted onto the site's parameters, replaces the call
    /// inside the lambda: a single-return companion stays an expression body, a multi-statement
    /// companion becomes the lambda's own block.
    Inline {
        use_site: u32,
        site_cp: u16,
        params: Vec<crate::ast::LambdaParam>,
        body: crate::ast::LambdaBody,
    },
    /// The call inside the lambda keeps its shape and names the companion's renamed member.
    RenameCall {
        use_site: u32,
        site_cp: u16,
        to: String,
    },
}

/// The proved inline plan for one site: the donor body with every parameter read substituted, and
/// the lambda parameters the inlined body is bound under.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClassSourceLambdaInline {
    pub(crate) params: Vec<crate::ast::LambdaParam>,
    pub(crate) body: crate::ast::LambdaBody,
}

/// Plans one companion-body inline: the helper's body, with every parameter read substituted by
/// the call-site argument the presentation already writes there.
///
/// A helper whose whole body is one `return` plans an [`crate::ast::LambdaBody::Expression`]. A
/// multi-statement helper plans a [`crate::ast::LambdaBody::Block`] under the narrower
/// statement subset [`LambdaDonorStatements`] proves: pure-value local declarations, sequential
/// call and field-update statements, one throwing `if` guard, and a final `return`, every
/// parameter read substituted in place so no evaluation is moved, deferred or duplicated.
///
/// `None` is a stated refusal, not a stop: the companion takes the rename branch instead. What
/// this proof requires, each item a structural fact of the two retained same-run ASTs:
///
/// * the helper's own run is complete, handler-free, not ragged, and its statements' anchors
///   cover every physical instruction of its body — the body this proof moves is the whole body
///   the class file states;
/// * the caller's run is not ragged and holds exactly one lambda expression at the candidate's
///   own site whose body is the plain companion call the `lambda@1` rule writes;
/// * the companion's declared parameters line up with the call's arguments by position — captured
///   arguments first, then one argument per lambda parameter, each the (possibly cast) lambda
///   parameter itself, so substitution is a rebinding and never a reordering;
/// * the donor holds no node the inline would change the meaning of: no nested lambda (its own
///   sites belong to the omitted member), no conditional, no short-circuit operator, no local
///   write, and no local that is not one of the companion's own parameters — `this` excepted for
///   an instance companion whose site binds the caller's own `this`; a multi-statement donor
///   additionally admits only the statement subset [`LambdaDonorStatements`] states, binds
///   every captured argument to a pure read (a value stable at the Java creation point), and
///   refuses a local whose name the chosen lambda scope or the caller's scope already holds;
/// * the chosen lambda parameter names — the companion's own, or the site's when the companion's
///   shadow anything in the caller's scope — bind every read the substituted body makes.
///
/// A captured argument is embedded exactly where the call already wrote it, so an effectful
/// capture producer only matters when the donor reads that parameter more than once; that one
/// case is refused here rather than rewritten. A multi-statement donor is held to the stricter
/// rule: every capture is a pure read, read however many times the body states.
pub(crate) fn plan_class_source_lambda_inline(
    candidate: &ClassSourceLambdaHelperCandidate,
    helper_ast: &ClassSourceMethodAst,
    caller_parameter_names: &[Option<String>],
    budget: &mut Budget,
) -> Result<Option<ClassSourceLambdaInline>, crate::stop::StopReason> {
    let caller = &candidate.projection;
    let helper = &helper_ast.projection;
    if caller.program.ragged || helper.program.ragged {
        return Ok(None);
    }
    if !helper.complete_code || helper.has_exception_handlers {
        return Ok(None);
    }
    // The two retained ASTs are the candidate's own members, and the helper's parameter names
    // are its descriptor's slots, in that order — a same-BCI AST of another member proves nothing.
    if helper.member != candidate.helper
        || caller.member != candidate.member
        || descriptor_parameter_count(&candidate.helper.descriptor.0)
            != Some(helper.parameter_names.len())
    {
        return Ok(None);
    }
    let helper_nodes = program_node_count(&helper.program);
    let caller_nodes = program_node_count(&caller.program);
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        helper_nodes.saturating_add(caller_nodes),
        Some(candidate.use_site),
    )?;
    crate::stop::poll(budget, Some(candidate.use_site))?;
    if helper_nodes > MAX_LAMBDA_HELPER_AST_NODES || caller_nodes > MAX_LAMBDA_HELPER_AST_NODES {
        return Ok(None);
    }
    let donor = match helper.program.stmts.as_slice() {
        [
            crate::ast::Stmt {
                kind: crate::ast::StmtKind::Return { value: Some(donor) },
                ..
            },
        ] => LambdaDonor::Expression(donor),
        // The multi-statement subset is decided once over the helper's whole statement list; every
        // expression it holds is then substituted by the same donor walker the single-return proof
        // uses.
        stmts => match LambdaDonorStatements::prove(stmts) {
            Some(statements) => LambdaDonor::Statements(statements),
            None => return Ok(None),
        },
    };
    if !lambda_helper_instruction_coverage(helper) {
        return Ok(None);
    }
    if helper.parameter_names.iter().any(Option::is_none) {
        return Ok(None);
    }
    let Some(helper_name) = candidate.helper.name.to_unicode() else {
        return Ok(None);
    };
    let Some(helper_owner) = candidate
        .helper_owner
        .to_unicode()
        .and_then(|name| crate::build::spell_reference(&name))
    else {
        return Ok(None);
    };
    let Some(lambda) =
        locate_lambda_expression(&caller.program.stmts, candidate.use_site, candidate.site_cp)
    else {
        return Ok(None);
    };
    let crate::ast::ExprKind::Lambda {
        params: lambda_params,
        body,
    } = &lambda.kind
    else {
        return Ok(None);
    };
    // Only the lambda's one expression can be the helper's forwarding call.
    let Some(body) = body.expression() else {
        return Ok(None);
    };
    let crate::ast::ExprKind::Call {
        receiver: Some(receiver),
        name,
        args,
    } = &body.kind
    else {
        return Ok(None);
    };
    // The forwarding call's receiver is the one the implementation kind states: the spelled
    // owner for a static companion, and the caller's bare `this` for the captured-receiver kinds
    // 5 and 7. For kind 5 this restates on the AST in hand the exact-`this` proof its candidate
    // was generated under; for kind 7 this plan is where that proof is made. Either way a bound
    // other instance never reaches the substitution below.
    let receiver_matches = match candidate.implementation_kind {
        6 => matches!(&receiver.kind, crate::ast::ExprKind::Path(owner) if owner == &helper_owner),
        5 | 7 => is_this_receiver(receiver),
        _ => false,
    };
    if !receiver_matches
        || name != &helper_name
        || helper.parameter_names.len() != args.len()
        || helper.parameter_names.len() < lambda_params.len()
    {
        return Ok(None);
    }
    let trailing = lambda_params.len();
    let capture_args = &args[..args.len() - trailing];
    let parameter_args = &args[args.len() - trailing..];
    // Each trailing argument must be the lambda's own parameter, possibly behind the casts the
    // site's adaptation proof wrote: substituting it is a rebinding of that one parameter.
    for (arg, param) in parameter_args.iter().zip(lambda_params) {
        let mut inner = arg;
        while let crate::ast::ExprKind::Cast {
            value,
            source_type_name: None,
            ..
        } = &inner.kind
        {
            inner = value;
        }
        if !matches!(&inner.kind, crate::ast::ExprKind::Local(local) if local == &param.name) {
            return Ok(None);
        }
    }
    // A block binds its SAM parameters only when the site wrote each one as the plain lambda
    // parameter — no conversion chain whose cast could throw or be deferred at the call — and the
    // helper's descriptor states exactly the lambda's own parameter types, so the rebinding is a
    // identity on both name and type.
    let exact_sam_binding = parameter_args.iter().zip(lambda_params).all(|(arg, param)| {
        matches!(&arg.kind, crate::ast::ExprKind::Local(name) if name == &param.name)
    }) && descriptor_parameter_types(&candidate.helper.descriptor.0).is_some_and(|types| {
        types.len() == helper.parameter_names.len()
            && types[types.len() - trailing..] == lambda_params.iter().map(|param| param.ty.clone()).collect::<Vec<_>>()
    });
    let companion_names: Vec<String> = helper.parameter_names
        [helper.parameter_names.len() - trailing..]
        .iter()
        .map(|name| name.clone().expect("checked parameter name"))
        .collect();
    if companion_names
        .iter()
        .any(|name| lambda_params.iter().any(|param| &param.name == name))
    {
        // The companion's own names reappearing as site parameter names would make the
        // substitution map ambiguous; the site spelling stays untouched instead.
        return Ok(None);
    }
    // The lambda parameter names the inlined body binds under: the companion's own when they
    // shadow nothing the caller's scope names — javac rejects a lambda parameter that shadows an
    // enclosing local, and the caller's parameters, declared locals and free reads are that
    // scope — and the site's own otherwise; the site's names were derived to be free of exactly
    // those collisions.
    let mut caller_scope: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    caller_scope.extend(caller_parameter_names.iter().flatten().cloned());
    collect_caller_scope_names(&caller.program.stmts, &mut caller_scope);
    for arg in capture_args {
        collect_free_locals(arg, &mut caller_scope);
    }
    let companion_policy = companion_names
        .iter()
        .all(|name| !caller_scope.contains(name));
    let site_policy = lambda_params
        .iter()
        .all(|param| !caller_scope.contains(&param.name));
    let params: Vec<crate::ast::LambdaParam> = if companion_policy {
        lambda_params
            .iter()
            .zip(&companion_names)
            .map(|(param, name)| crate::ast::LambdaParam {
                ty: param.ty.clone(),
                name: name.clone(),
            })
            .collect()
    } else if site_policy {
        lambda_params.clone()
    } else {
        return Ok(None);
    };
    // Every companion parameter binds to the argument the call already writes: the captured
    // expressions verbatim, the trailing ones as the chosen names behind the site's own
    // conversion chain.
    let mut bindings: Vec<(String, crate::ast::Expr)> = helper
        .parameter_names
        .iter()
        .zip(args)
        .map(|(name, arg)| (name.clone().expect("checked parameter name"), arg.clone()))
        .collect();
    let capture_count = bindings.len() - trailing;
    if companion_policy {
        for (index, binding) in bindings.iter_mut().skip(capture_count).enumerate() {
            binding.1 = rebind_site_parameter(
                &binding.1,
                lambda_params[index].name.as_str(),
                params[index].name.as_str(),
                lambda_params[index].ty.clone(),
            );
        }
    }
    // No two parameters may bind the same expression: a duplicated producer would run twice in
    // the inlined body where the call evaluated it once.
    for (index, (_, left)) in bindings.iter().enumerate() {
        if bindings
            .iter()
            .skip(index + 1)
            .any(|(_, right)| left == right)
        {
            return Ok(None);
        }
    }
    let map: std::collections::BTreeMap<String, crate::ast::Expr> = bindings.into_iter().collect();
    // A captured-receiver companion's `this` reads the caller's own `this` the arrow captures.
    let this_is_bound = matches!(candidate.implementation_kind, 5 | 7);
    let empty = std::collections::BTreeSet::new();
    let body = match donor {
        LambdaDonor::Expression(donor) => {
            // An effectful captured producer may be embedded once; a second read duplicates its
            // effect.
            let mut read_counts = std::collections::BTreeMap::<String, usize>::new();
            count_parameter_reads(donor, &map, &mut read_counts);
            for (name, count) in read_counts {
                if count > 1 && !map.get(&name).is_some_and(|expr| is_pure_read(&expr.kind)) {
                    return Ok(None);
                }
            }
            let Some(body) = substitute_lambda_donor(
                donor,
                &map,
                &empty,
                this_is_bound,
                candidate.use_site,
                budget,
            )?
            else {
                return Ok(None);
            };
            crate::ast::LambdaBody::Expression(Box::new(body))
        }
        LambdaDonor::Statements(statements) => {
            if !exact_sam_binding || !lambda_block_return_is_identity(caller, candidate) {
                return Ok(None);
            }
            // A block embeds every capture at each of its reads, so only a capture that is a
            // pure read — a value the enclosing scope holds and the creation point fixes — is
            // admitted, whatever the helper's own name policy chose for the parameters.
            if (0..capture_count).any(|index| {
                map.get(
                    &helper.parameter_names[index]
                        .clone()
                        .expect("checked parameter name"),
                )
                .is_some_and(|expr| !is_pure_read(&expr.kind))
            }) {
                return Ok(None);
            }
            // A helper local is declared inside the lambda's own block: javac rejects a local that
            // shadows an enclosing name or a parameter, so any such collision refuses the plan.
            if statements.locals.iter().any(|local| {
                caller_scope.contains(local) || params.iter().any(|param| &param.name == local)
            }) {
                return Ok(None);
            }
            let Some(stmts) = substitute_lambda_donor_statements(
                statements.stmts,
                &map,
                &statements.locals,
                this_is_bound,
                &candidate.member,
                Some(&helper_ast.projection.member),
                candidate.use_site,
                budget,
            )?
            else {
                return Ok(None);
            };
            crate::ast::LambdaBody::Block(stmts)
        }
    };
    Ok(Some(ClassSourceLambdaInline { params, body }))
}

/// Which shape of helper body the plan moves: one `return` expression, or the multi-statement
/// subset [`LambdaDonorStatements`] proves.
enum LambdaDonor<'a> {
    Expression(&'a crate::ast::Expr),
    Statements(LambdaDonorStatements<'a>),
}

/// The multi-statement donor subset the block inline admits, proved once over the helper's whole
/// statement list: pure-value local declarations, sequential expression (call) and field-update
/// statements, and a final `return` — directly, or behind one throwing `if` guard whose `else`
/// arm is the same admitted tail (the shape a `ifge` past an `athrow` recovers to). Nothing here
/// moves, defers, repeats or omits an evaluation: the statements are re-emitted in the order the
/// helper states them, with each parameter read substituted in place.
#[derive(Clone, Debug, Eq, PartialEq)]
struct LambdaDonorStatements<'a> {
    stmts: &'a [crate::ast::Stmt],
    /// The names the helper's own block declares.
    locals: std::collections::BTreeSet<String>,
}

impl<'a> LambdaDonorStatements<'a> {
    /// `None` for any statement outside the subset.
    fn prove(stmts: &'a [crate::ast::Stmt]) -> Option<Self> {
        use crate::ast::StmtKind;
        let (last, leading) = stmts.split_last()?;
        let mut locals = std::collections::BTreeSet::new();
        match &last.kind {
            StmtKind::Return { .. } => {}
            StmtKind::If {
                cond: _,
                then_body,
                else_body,
            } if matches!(then_body.as_slice(), [throw] if matches!(throw.kind, StmtKind::Throw { .. })) =>
            {
                // The guard's `throw` arm is outside the `else` block's scope: it may read no
                // local that block declares.
                let tail = Self::prove(else_body)?;
                let mut read = std::collections::BTreeSet::new();
                let StmtKind::Throw { value } = &then_body[0].kind else {
                    unreachable!("matched above")
                };
                collect_free_locals(value, &mut read);
                if read.iter().any(|name| tail.locals.contains(name)) {
                    return None;
                }
                locals.extend(tail.locals);
            }
            _ => return None,
        }
        for statement in leading {
            match &statement.kind {
                StmtKind::Declare {
                    name,
                    value: Some(_),
                    ..
                } => {
                    if !locals.insert(name.clone()) {
                        return None;
                    }
                }
                StmtKind::Expr(_) | StmtKind::FieldAssign { .. } => {}
                _ => return None,
            }
        }
        Some(Self { stmts, locals })
    }
}

/// The same statement with another shape, keeping the anchors the proof found it under.
fn rekind_statement(statement: &crate::ast::Stmt, kind: crate::ast::StmtKind) -> crate::ast::Stmt {
    let mut rebuilt = statement.clone();
    rebuilt.kind = kind;
    rebuilt
}

/// Substitutes every parameter read in each expression of the admitted donor statements, refusing
/// the same expression shapes [`substitute_lambda_donor`] refuses. Statements outside the
/// admitted subset are not reached: [`LambdaDonorStatements::prove`] has already refused them.
///
/// Every rebuilt node keeps its own anchors; an anchor naming no member is stated as the donor's,
/// so a donor BCI that coincides with a caller BCI is told apart by the member, while an anchor
/// that already names a member — the caller's own argument nodes — is left as it is.
#[allow(clippy::too_many_arguments)]
fn substitute_lambda_donor_statements(
    statements: &[crate::ast::Stmt],
    bindings: &std::collections::BTreeMap<String, crate::ast::Expr>,
    locals: &std::collections::BTreeSet<String>,
    this_is_bound: bool,
    caller: &PhysicalMethodId,
    donor: Option<&PhysicalMethodId>,
    use_site: u32,
    budget: &mut Budget,
) -> Result<Option<Vec<crate::ast::Stmt>>, crate::stop::StopReason> {
    use crate::ast::StmtKind;
    // The site's binding expressions are the caller's nodes: an anchor of theirs that names no
    // member is stated as the caller's before any donor node is rebuilt beside them, so the
    // donor binding below cannot claim a caller node that happens to share a BCI with the donor.
    let bindings: std::collections::BTreeMap<String, crate::ast::Expr> = bindings
        .iter()
        .map(|(name, expression)| {
            let mut expression = expression.clone();
            for_each_expression_mut(&mut expression, &mut |node| {
                node.origin = node.origin.clone().in_body(Some(caller));
            });
            (name.clone(), expression)
        })
        .collect();
    let bindings = &bindings;
    let mut rebuilt = Vec::with_capacity(statements.len());
    for statement in statements {
        crate::stop::poll(budget, Some(use_site))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(use_site),
        )?;
        let mut substitute = |expr: &crate::ast::Expr| {
            substitute_lambda_donor(expr, bindings, locals, this_is_bound, use_site, budget)
        };
        let kind = match &statement.kind {
            StmtKind::Declare {
                ty,
                source_type_name,
                name,
                value: Some(value),
            } => {
                let Some(value) = substitute(value)? else {
                    return Ok(None);
                };
                StmtKind::Declare {
                    ty: ty.clone(),
                    source_type_name: source_type_name.clone(),
                    name: name.clone(),
                    value: Some(value),
                }
            }
            StmtKind::Expr(value) => StmtKind::Expr(match substitute(value)? {
                Some(value) => value,
                None => return Ok(None),
            }),
            StmtKind::FieldAssign {
                receiver,
                name,
                op,
                value,
            } => {
                let receiver = match receiver {
                    Some(receiver) => match substitute(receiver)? {
                        Some(receiver) => Some(receiver),
                        None => return Ok(None),
                    },
                    None => None,
                };
                let Some(value) = substitute(value)? else {
                    return Ok(None);
                };
                StmtKind::FieldAssign {
                    receiver,
                    name: name.clone(),
                    op: *op,
                    value,
                }
            }
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                let Some(cond) = substitute(cond)? else {
                    return Ok(None);
                };
                let Some(then_body) = substitute_lambda_donor_statements(
                    then_body,
                    bindings,
                    locals,
                    this_is_bound,
                    caller,
                    donor,
                    use_site,
                    budget,
                )?
                else {
                    return Ok(None);
                };
                let Some(else_body) = substitute_lambda_donor_statements(
                    else_body,
                    bindings,
                    locals,
                    this_is_bound,
                    caller,
                    donor,
                    use_site,
                    budget,
                )?
                else {
                    return Ok(None);
                };
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                }
            }
            StmtKind::Throw { value } => StmtKind::Throw {
                value: match substitute(value)? {
                    Some(value) => value,
                    None => return Ok(None),
                },
            },
            StmtKind::Return { value } => StmtKind::Return {
                value: match value {
                    Some(value) => match substitute(value)? {
                        Some(value) => Some(value),
                        None => return Ok(None),
                    },
                    None => None,
                },
            },
            _ => return Ok(None),
        };
        let mut statement = rekind_statement(statement, kind);
        if let Some(donor) = donor {
            statement.origin = statement.origin.in_body(Some(donor));
            for_each_statement_expression_mut(
                std::slice::from_mut(&mut statement),
                &mut |expression| {
                    expression.origin = expression.origin.in_body(Some(donor));
                },
            );
        }
        rebuilt.push(statement);
    }
    Ok(Some(rebuilt))
}

/// The same expression node with another shape, keeping the origin and the presented type the
/// proof found the node under.
fn rekind(expression: &crate::ast::Expr, kind: crate::ast::ExprKind) -> crate::ast::Expr {
    let mut rebuilt = expression.clone();
    rebuilt.kind = kind;
    rebuilt
}

/// Rebinds one site parameter name to its chosen inlined name inside the cast chain the site's
/// adaptation wrote, preserving the conversions the lambda's own proof produced.
fn rebind_site_parameter(
    arg: &crate::ast::Expr,
    from: &str,
    to: &str,
    declared: crate::ast::Type,
) -> crate::ast::Expr {
    match &arg.kind {
        crate::ast::ExprKind::Cast {
            ty,
            value,
            source_type_name,
        } => rekind(
            arg,
            crate::ast::ExprKind::Cast {
                ty: ty.clone(),
                value: Box::new(rebind_site_parameter(value, from, to, declared)),
                source_type_name: source_type_name.clone(),
            },
        ),
        crate::ast::ExprKind::Local(local) if local == from => crate::ast::Expr::new(
            crate::ast::ExprKind::Local(to.to_string()),
            arg.origin.clone(),
        )
        .presenting(declared),
        _ => arg.clone(),
    }
}

/// Substitutes every parameter read in the donor with its bound expression, refusing the node
/// kinds whose meaning an inline would change (a nested lambda's own sites, control flow, writes)
/// and every local that is not one of the companion's parameters. `this` passes through for an
/// instance companion whose site binds the caller's own `this` — the one receiver shape the plan
/// admitted.
fn substitute_lambda_donor(
    expression: &crate::ast::Expr,
    bindings: &std::collections::BTreeMap<String, crate::ast::Expr>,
    locals: &std::collections::BTreeSet<String>,
    this_is_bound: bool,
    use_site: u32,
    budget: &mut Budget,
) -> Result<Option<crate::ast::Expr>, crate::stop::StopReason> {
    use crate::ast::{BinaryOp, ExprKind};
    crate::stop::poll(budget, Some(use_site))?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(use_site),
    )?;
    let rebuilt: Option<ExprKind> = match &expression.kind {
        ExprKind::Local(name) => {
            if this_is_bound && name == "this" {
                Some(expression.kind.clone())
            } else if locals.contains(name) {
                // A local the donor's own block declares reads that declaration; the plan moves
                // the declaration with it.
                Some(expression.kind.clone())
            } else {
                return Ok(bindings.get(name).cloned());
            }
        }
        ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. } => Some(expression.kind.clone()),
        // Writes, control flow and a nested lambda's own sites are the shapes the rename branch
        // keeps physical; `super` names a member the lambda's scope cannot reach.
        ExprKind::LocalAssign { .. }
        | ExprKind::ArrayAssign { .. }
        | ExprKind::PostfixUpdate { .. }
        | ExprKind::PrefixUpdate { .. }
        | ExprKind::Conditional { .. }
        | ExprKind::IntegerSwitch { .. }
        | ExprKind::TypeSwitch { .. }
        | ExprKind::Lambda { .. }
        | ExprKind::Super { .. } => None,
        ExprKind::InstanceOf { value, ty, binding } => {
            // A pattern binding names a local this substitution has not proved: the node stays
            // as it is rather than carrying the name into another scope.
            if binding.is_some() {
                return Ok(None);
            }
            let rebuilt =
                substitute_lambda_donor(value, bindings, locals, this_is_bound, use_site, budget)?;
            rebuilt.map(|value| ExprKind::InstanceOf {
                value: Box::new(value),
                ty: ty.clone(),
                binding: None,
            })
        }
        ExprKind::Call {
            receiver,
            name,
            args,
        } => {
            let mut rebuilt_args = Vec::with_capacity(args.len());
            for arg in args {
                let Some(arg) = substitute_lambda_donor(
                    arg,
                    bindings,
                    locals,
                    this_is_bound,
                    use_site,
                    budget,
                )?
                else {
                    return Ok(None);
                };
                rebuilt_args.push(arg);
            }
            let rebuilt_receiver = match receiver {
                Some(receiver) => Some(Box::new(
                    match substitute_lambda_donor(
                        receiver,
                        bindings,
                        locals,
                        this_is_bound,
                        use_site,
                        budget,
                    )? {
                        Some(receiver) => receiver,
                        None => return Ok(None),
                    },
                )),
                None => None,
            };
            Some(ExprKind::Call {
                receiver: rebuilt_receiver,
                name: name.clone(),
                args: rebuilt_args,
            })
        }
        ExprKind::New {
            ty,
            qualifier,
            member_name,
            diamond,
            args,
        } => {
            let mut rebuilt_args = Vec::with_capacity(args.len());
            for arg in args {
                let Some(arg) = substitute_lambda_donor(
                    arg,
                    bindings,
                    locals,
                    this_is_bound,
                    use_site,
                    budget,
                )?
                else {
                    return Ok(None);
                };
                rebuilt_args.push(arg);
            }
            let rebuilt_qualifier = match qualifier {
                Some(qualifier) => Some(Box::new(
                    match substitute_lambda_donor(
                        qualifier,
                        bindings,
                        locals,
                        this_is_bound,
                        use_site,
                        budget,
                    )? {
                        Some(qualifier) => qualifier,
                        None => return Ok(None),
                    },
                )),
                None => None,
            };
            Some(ExprKind::New {
                ty: ty.clone(),
                qualifier: rebuilt_qualifier,
                member_name: member_name.clone(),
                diamond: *diamond,
                args: rebuilt_args,
            })
        }
        ExprKind::MethodReference { qualifier, name } => {
            let rebuilt = substitute_lambda_donor(
                qualifier,
                bindings,
                locals,
                this_is_bound,
                use_site,
                budget,
            )?;
            rebuilt.map(|qualifier| ExprKind::MethodReference {
                qualifier: Box::new(qualifier),
                name: name.clone(),
            })
        }
        ExprKind::Field { receiver, name } => {
            let rebuilt = substitute_lambda_donor(
                receiver,
                bindings,
                locals,
                this_is_bound,
                use_site,
                budget,
            )?;
            rebuilt.map(|receiver| ExprKind::Field {
                receiver: Box::new(receiver),
                name: name.clone(),
            })
        }
        ExprKind::Index { array, index } => {
            let Some(array) =
                substitute_lambda_donor(array, bindings, locals, this_is_bound, use_site, budget)?
            else {
                return Ok(None);
            };
            let Some(index) =
                substitute_lambda_donor(index, bindings, locals, this_is_bound, use_site, budget)?
            else {
                return Ok(None);
            };
            Some(ExprKind::Index {
                array: Box::new(array),
                index: Box::new(index),
            })
        }
        ExprKind::ArrayLength { array } => {
            let rebuilt =
                substitute_lambda_donor(array, bindings, locals, this_is_bound, use_site, budget)?;
            rebuilt.map(|array| ExprKind::ArrayLength {
                array: Box::new(array),
            })
        }
        ExprKind::NewArray {
            element,
            lengths,
            initializers,
            total_dimensions,
        } => {
            let mut rebuilt_lengths = Vec::with_capacity(lengths.len());
            for length in lengths {
                let Some(length) = substitute_lambda_donor(
                    length,
                    bindings,
                    locals,
                    this_is_bound,
                    use_site,
                    budget,
                )?
                else {
                    return Ok(None);
                };
                rebuilt_lengths.push(length);
            }
            let rebuilt_initializers = match initializers {
                Some(initializers) => {
                    let mut rebuilt = Vec::with_capacity(initializers.len());
                    for initializer in initializers {
                        let Some(initializer) = substitute_lambda_donor(
                            initializer,
                            bindings,
                            locals,
                            this_is_bound,
                            use_site,
                            budget,
                        )?
                        else {
                            return Ok(None);
                        };
                        rebuilt.push(initializer);
                    }
                    Some(rebuilt)
                }
                None => None,
            };
            Some(ExprKind::NewArray {
                element: element.clone(),
                lengths: rebuilt_lengths,
                initializers: rebuilt_initializers,
                total_dimensions: *total_dimensions,
            })
        }
        ExprKind::Binary { op, left, right } => {
            if matches!(op, BinaryOp::LogicalAnd | BinaryOp::LogicalOr) {
                return Ok(None);
            }
            let Some(left) =
                substitute_lambda_donor(left, bindings, locals, this_is_bound, use_site, budget)?
            else {
                return Ok(None);
            };
            let Some(right) =
                substitute_lambda_donor(right, bindings, locals, this_is_bound, use_site, budget)?
            else {
                return Ok(None);
            };
            Some(ExprKind::Binary {
                op: *op,
                left: Box::new(left),
                right: Box::new(right),
            })
        }
        ExprKind::Concat { parts } => {
            let mut rebuilt = Vec::with_capacity(parts.len());
            for part in parts {
                let Some(value) = substitute_lambda_donor(
                    &part.value,
                    bindings,
                    locals,
                    this_is_bound,
                    use_site,
                    budget,
                )?
                else {
                    return Ok(None);
                };
                rebuilt.push(crate::ast::ConcatPart::new(part.parameter.clone(), value));
            }
            Some(ExprKind::Concat { parts: rebuilt })
        }
        ExprKind::Cast {
            ty,
            value,
            source_type_name,
        } => {
            let rebuilt =
                substitute_lambda_donor(value, bindings, locals, this_is_bound, use_site, budget)?;
            rebuilt.map(|value| ExprKind::Cast {
                ty: ty.clone(),
                value: Box::new(value),
                source_type_name: source_type_name.clone(),
            })
        }
        ExprKind::Not { value } => {
            let rebuilt =
                substitute_lambda_donor(value, bindings, locals, this_is_bound, use_site, budget)?;
            rebuilt.map(|value| ExprKind::Not {
                value: Box::new(value),
            })
        }
        ExprKind::Neg { value } => {
            let rebuilt =
                substitute_lambda_donor(value, bindings, locals, this_is_bound, use_site, budget)?;
            rebuilt.map(|value| ExprKind::Neg {
                value: Box::new(value),
            })
        }
    };
    Ok(rebuilt.map(|kind| rekind(expression, kind)))
}

/// Every name the caller's own scope binds: its declared and assigned locals, its loop, resource
/// and catch names, its parameters (supplied by the caller), and every local its expressions read
/// freely. A lambda parameter that shadows any of these is a compile error, so the companion's
/// parameter names are admitted only outside this set.
fn collect_caller_scope_names(
    statements: &[crate::ast::Stmt],
    names: &mut std::collections::BTreeSet<String>,
) {
    use crate::ast::StmtKind;
    for statement in statements {
        match &statement.kind {
            StmtKind::Declare { name, .. }
            | StmtKind::Assign { name, .. }
            | StmtKind::ForEach { name, .. } => {
                names.insert(name.clone());
            }
            _ => {}
        }
        for_each_statement_value_expression(std::slice::from_ref(statement), &mut |expression| {
            collect_free_locals(expression, names);
        });
        match &statement.kind {
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => {
                collect_caller_scope_names(then_body, names);
                collect_caller_scope_names(else_body, names);
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::Synchronized { body, .. } => collect_caller_scope_names(body, names),
            StmtKind::For {
                init, update, body, ..
            } => {
                collect_caller_scope_names(std::slice::from_ref(init), names);
                collect_caller_scope_names(std::slice::from_ref(update), names);
                collect_caller_scope_names(body, names);
            }
            StmtKind::ForEach { body, .. } => collect_caller_scope_names(body, names),
            StmtKind::Switch { arms, .. } => {
                for arm in arms {
                    collect_caller_scope_names(&arm.body, names);
                }
            }
            StmtKind::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                for resource in resources {
                    names.insert(resource.name.clone());
                }
                for catch in catches {
                    names.insert(catch.name.clone());
                    collect_caller_scope_names(&catch.body, names);
                }
                collect_caller_scope_names(body, names);
                if let Some(body) = finally_body {
                    collect_caller_scope_names(body, names);
                }
            }
            _ => {}
        }
    }
}

/// One part of a nested block's statements, as [`for_each_statement_parts`] visits it.
enum StatementPart<'a> {
    Statement(&'a crate::ast::Stmt),
    Expression(&'a crate::ast::Expr),
}

/// Walks the statements of one nested block — a lambda's block body — in source order, visiting
/// every statement (nested bodies included) and every expression that is a direct operand of one
/// of them. An expression's own children are left to the visitor: the walkers over expressions
/// already handle a nested lambda's parameter shadowing, and walking the children here as well
/// would count a read twice.
fn for_each_statement_parts<'a>(
    statements: &'a [crate::ast::Stmt],
    visit: &mut dyn FnMut(StatementPart<'a>) -> Result<(), StopReason>,
) -> Result<(), StopReason> {
    use crate::ast::StmtKind;
    fn expression<'a>(
        expr: &'a crate::ast::Expr,
        visit: &mut dyn FnMut(StatementPart<'a>) -> Result<(), StopReason>,
    ) -> Result<(), StopReason> {
        visit(StatementPart::Expression(expr))
    }
    fn body<'a>(
        stmts: &'a [crate::ast::Stmt],
        visit: &mut dyn FnMut(StatementPart<'a>) -> Result<(), StopReason>,
    ) -> Result<(), StopReason> {
        for_each_statement_parts(stmts, visit)
    }
    for stmt in statements {
        visit(StatementPart::Statement(stmt))?;
        match &stmt.kind {
            StmtKind::Declare { value, .. } => {
                if let Some(value) = value {
                    expression(value, visit)?;
                }
            }
            StmtKind::Assign { value, .. } | StmtKind::Expr(value) | StmtKind::Throw { value } => {
                expression(value, visit)?
            }
            StmtKind::Assert { cond, message } => {
                expression(cond, visit)?;
                if let Some(message) = message {
                    expression(message, visit)?;
                }
            }
            StmtKind::FieldAssign {
                receiver, value, ..
            } => {
                if let Some(receiver) = receiver {
                    expression(receiver, visit)?;
                }
                expression(value, visit)?;
            }
            StmtKind::IndexAssign {
                array,
                index,
                value,
                ..
            } => {
                expression(array, visit)?;
                expression(index, visit)?;
                expression(value, visit)?;
            }
            StmtKind::ConstructorCall { args, .. } => {
                for arg in args {
                    expression(arg, visit)?;
                }
            }
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    expression(value, visit)?;
                }
            }
            StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                expression(cond, visit)?;
                body(then_body, visit)?;
                body(else_body, visit)?;
            }
            StmtKind::While {
                cond, body: inner, ..
            }
            | StmtKind::DoWhile {
                cond, body: inner, ..
            } => {
                expression(cond, visit)?;
                body(inner, visit)?;
            }
            StmtKind::For {
                init,
                cond,
                update,
                body: inner,
                ..
            } => {
                body(std::slice::from_ref(init), visit)?;
                expression(cond, visit)?;
                body(std::slice::from_ref(update), visit)?;
                body(inner, visit)?;
            }
            StmtKind::ForEach {
                iterable,
                body: inner,
                ..
            } => {
                expression(iterable, visit)?;
                body(inner, visit)?;
            }
            StmtKind::Switch { value, arms } => {
                expression(value, visit)?;
                for arm in arms {
                    body(&arm.body, visit)?;
                }
            }
            StmtKind::Try {
                resources,
                catches,
                body: inner,
                finally_body,
            } => {
                for resource in resources {
                    expression(&resource.value, visit)?;
                }
                for catch in catches {
                    body(&catch.body, visit)?;
                }
                body(inner, visit)?;
                if let Some(finally_body) = finally_body {
                    body(finally_body, visit)?;
                }
            }
            StmtKind::Synchronized { lock, body: inner } => {
                expression(lock, visit)?;
                body(inner, visit)?;
            }
        }
    }
    Ok(())
}

/// The locals one expression reads — the names a lambda parameter must not shadow. A nested
/// lambda's own parameters shadow only inside that lambda, so they are not free names here.
fn collect_free_locals(
    expression: &crate::ast::Expr,
    names: &mut std::collections::BTreeSet<String>,
) {
    use crate::ast::ExprKind;
    match &expression.kind {
        ExprKind::Local(name) => {
            names.insert(name.clone());
        }
        ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
        ExprKind::LocalAssign { name, value, .. } => {
            names.insert(name.clone());
            collect_free_locals(value, names);
        }
        ExprKind::ArrayAssign { target, value, .. } => {
            collect_free_locals(target, names);
            collect_free_locals(value, names);
        }
        ExprKind::InstanceOf { value, .. } => collect_free_locals(value, names),
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                collect_free_locals(receiver, names);
            }
            for arg in args {
                collect_free_locals(arg, names);
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                collect_free_locals(qualifier, names);
            }
            for arg in args {
                collect_free_locals(arg, names);
            }
        }
        ExprKind::Lambda { params, body } => {
            let shadowed: std::collections::BTreeSet<String> =
                params.iter().map(|param| param.name.clone()).collect();
            let mut inner = std::collections::BTreeSet::new();
            match body {
                crate::ast::LambdaBody::Expression(body) => collect_free_locals(body, &mut inner),
                // The block's statements are the lambda's own scope: their reads are free names of
                // the lambda, past its parameters and past any nested lambda's parameters.
                crate::ast::LambdaBody::Block(stmts) => {
                    for_each_statement_parts(stmts, &mut |part| {
                        if let StatementPart::Expression(expression) = part {
                            collect_free_locals(expression, &mut inner);
                        }
                        Ok(())
                    })
                    .unwrap_or_else(|stop| unreachable!("{stop:?}"));
                }
            }
            names.extend(inner.difference(&shadowed).cloned());
        }
        ExprKind::MethodReference { qualifier, .. } => collect_free_locals(qualifier, names),
        ExprKind::Field { receiver, .. } => collect_free_locals(receiver, names),
        ExprKind::ArrayLength { array } => collect_free_locals(array, names),
        ExprKind::Index { array, index } => {
            collect_free_locals(array, names);
            collect_free_locals(index, names);
        }
        ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
            collect_free_locals(target, names)
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for length in lengths {
                collect_free_locals(length, names);
            }
            for initializer in initializers.iter().flatten() {
                collect_free_locals(initializer, names);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_free_locals(left, names);
            collect_free_locals(right, names);
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            collect_free_locals(test, names);
            collect_free_locals(when_true, names);
            collect_free_locals(when_false, names);
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            collect_free_locals(selector, names);
            for arm in arms {
                collect_free_locals(&arm.value, names);
            }
            collect_free_locals(default, names);
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            collect_free_locals(selector, names);
            for arm in arms {
                let mut inner = std::collections::BTreeSet::new();
                for expression in arm.expressions() {
                    collect_free_locals(expression, &mut inner);
                }
                arm.label.for_each_binding(&mut |binding| {
                    inner.remove(binding);
                });
                names.extend(inner);
            }
            if let Some(default) = default {
                collect_free_locals(default, names);
            }
        }
        ExprKind::Concat { parts } => {
            for part in parts {
                collect_free_locals(&part.value, names);
            }
        }
        ExprKind::Cast { value, .. } => collect_free_locals(value, names),
        ExprKind::Not { value } | ExprKind::Neg { value } => collect_free_locals(value, names),
    }
}

/// Whether an expression only reads a value the enclosing scope already holds — embedding it any
/// number of times evaluates nothing new.
fn is_pure_read(kind: &crate::ast::ExprKind) -> bool {
    use crate::ast::ExprKind;
    matches!(
        kind,
        ExprKind::Local(_)
            | ExprKind::Integer(_)
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_)
            | ExprKind::Str(_)
            | ExprKind::Null
            | ExprKind::Path(_)
            | ExprKind::QualifiedThis { .. }
    )
}

/// How many times the donor reads each bound parameter.
fn count_parameter_reads(
    expression: &crate::ast::Expr,
    bindings: &std::collections::BTreeMap<String, crate::ast::Expr>,
    counts: &mut std::collections::BTreeMap<String, usize>,
) {
    use crate::ast::ExprKind;
    if let ExprKind::Local(name) = &expression.kind
        && bindings.contains_key(name)
    {
        *counts.entry(name.clone()).or_default() += 1;
    }
    match &expression.kind {
        ExprKind::Local(_)
        | ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
        ExprKind::LocalAssign { value, .. } => {
            count_parameter_reads(value, bindings, counts);
        }
        ExprKind::ArrayAssign { target, value, .. } => {
            count_parameter_reads(target, bindings, counts);
            count_parameter_reads(value, bindings, counts);
        }
        ExprKind::InstanceOf { value, .. } => count_parameter_reads(value, bindings, counts),
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                count_parameter_reads(receiver, bindings, counts);
            }
            for arg in args {
                count_parameter_reads(arg, bindings, counts);
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                count_parameter_reads(qualifier, bindings, counts);
            }
            for arg in args {
                count_parameter_reads(arg, bindings, counts);
            }
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Expression(body),
            ..
        } => count_parameter_reads(body, bindings, counts),
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Block(stmts),
            ..
        } => for_each_statement_parts(stmts, &mut |part| {
            if let StatementPart::Expression(expression) = part {
                count_parameter_reads(expression, bindings, counts);
            }
            Ok(())
        })
        .unwrap_or_else(|stop| unreachable!("{stop:?}")),
        ExprKind::MethodReference { qualifier, .. } => {
            count_parameter_reads(qualifier, bindings, counts)
        }
        ExprKind::Field { receiver, .. } => count_parameter_reads(receiver, bindings, counts),
        ExprKind::ArrayLength { array } => count_parameter_reads(array, bindings, counts),
        ExprKind::Index { array, index } => {
            count_parameter_reads(array, bindings, counts);
            count_parameter_reads(index, bindings, counts);
        }
        ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
            count_parameter_reads(target, bindings, counts)
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for length in lengths {
                count_parameter_reads(length, bindings, counts);
            }
            for initializer in initializers.iter().flatten() {
                count_parameter_reads(initializer, bindings, counts);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            count_parameter_reads(left, bindings, counts);
            count_parameter_reads(right, bindings, counts);
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            count_parameter_reads(test, bindings, counts);
            count_parameter_reads(when_true, bindings, counts);
            count_parameter_reads(when_false, bindings, counts);
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            count_parameter_reads(selector, bindings, counts);
            for arm in arms {
                count_parameter_reads(&arm.value, bindings, counts);
            }
            count_parameter_reads(default, bindings, counts);
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            count_parameter_reads(selector, bindings, counts);
            for arm in arms {
                let mut inner = std::collections::BTreeMap::new();
                for expression in arm.expressions() {
                    count_parameter_reads(expression, bindings, &mut inner);
                }
                arm.label.for_each_binding(&mut |binding| {
                    inner.remove(binding);
                });
                for (name, reads) in inner {
                    *counts.entry(name).or_default() += reads;
                }
            }
            if let Some(default) = default {
                count_parameter_reads(default, bindings, counts);
            }
        }
        ExprKind::Concat { parts } => {
            for part in parts {
                count_parameter_reads(&part.value, bindings, counts);
            }
        }
        ExprKind::Cast { value, .. } => count_parameter_reads(value, bindings, counts),
        ExprKind::Not { value } | ExprKind::Neg { value } => {
            count_parameter_reads(value, bindings, counts)
        }
    }
}

/// Walks only the expressions a statement holds directly — its own values, conditions and
/// arguments — without descending into nested expressions. Scope collection uses this so a
/// nested lambda's own parameters never leak into the caller's scope as free names.
fn for_each_statement_value_expression<'a>(
    statements: &'a [crate::ast::Stmt],
    visit: &mut dyn FnMut(&'a crate::ast::Expr),
) {
    use crate::ast::StmtKind;
    for statement in statements {
        match &statement.kind {
            StmtKind::Declare { value, .. } => {
                if let Some(value) = value {
                    visit(value);
                }
            }
            StmtKind::Assign { value, .. } | StmtKind::Expr(value) | StmtKind::Throw { value } => {
                visit(value)
            }
            StmtKind::Assert { cond, message } => {
                visit(cond);
                if let Some(message) = message {
                    visit(message);
                }
            }
            StmtKind::FieldAssign {
                receiver, value, ..
            } => {
                if let Some(receiver) = receiver {
                    visit(receiver);
                }
                visit(value);
            }
            StmtKind::IndexAssign {
                array,
                index,
                value,
                ..
            } => {
                visit(array);
                visit(index);
                visit(value);
            }
            StmtKind::ConstructorCall { args, .. } => {
                for arg in args {
                    visit(arg);
                }
            }
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    visit(value);
                }
            }
            StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
            StmtKind::If { cond, .. } => visit(cond),
            StmtKind::While { cond, .. } | StmtKind::DoWhile { cond, .. } => visit(cond),
            StmtKind::For {
                init, cond, update, ..
            } => {
                for_each_statement_value_expression(std::slice::from_ref(init), visit);
                visit(cond);
                for_each_statement_value_expression(std::slice::from_ref(update), visit);
            }
            StmtKind::ForEach { iterable, .. } => visit(iterable),
            StmtKind::Switch { value, .. } => visit(value),
            StmtKind::Try { resources, .. } => {
                for resource in resources {
                    visit(&resource.value);
                }
            }
            StmtKind::Synchronized { lock, .. } => visit(lock),
        }
    }
}

/// Locates the lambda expression one site wrote: its primary anchor is the `invokedynamic`
/// instruction's own BCI and constant-pool entry, which no other node claims as its primary.
fn locate_lambda_expression(
    statements: &[crate::ast::Stmt],
    use_site: u32,
    site_cp: u16,
) -> Option<&crate::ast::Expr> {
    let mut found = None;
    for_each_statement_expression(statements, &mut |expression| {
        if found.is_none()
            && matches!(&expression.kind, crate::ast::ExprKind::Lambda { .. })
            && expression.origin.primary().bci() == use_site
            && expression.origin.primary().cp() == Some(site_cp)
        {
            found = Some(expression);
        }
    });
    found
}

/// Whether an expression is the bare `this` — the only receiver an instance companion's
/// forwarding call admits for the captured-receiver kinds 5 and 7.
fn is_this_receiver(receiver: &crate::ast::Expr) -> bool {
    matches!(&receiver.kind, crate::ast::ExprKind::Local(local) if local == "this")
}

/// The receiver proof of the kind 5 companion candidates among `helpers` — the same-run helpers
/// this caller's presented sites name. For every virtual one, the lambda this run wrote at the
/// helper's own site exists, its body is one expression, and that expression is the call of the
/// companion's own name on the caller's bare `this`. Any other receiver — another instance, a
/// field, a cast — states that the site bound a different instance, and its `(use_site, site_cp)`
/// is absent from the answer.
///
/// One walk of the caller's whole program answers every virtual helper at once, each lambda
/// looked up by its exact `(BCI, CP)` anchor, charged per visited expression under the same
/// rule [`unclosed_lambda_quote`] walks by; with no virtual helper nothing is walked or charged.
fn virtual_companions_forwarding_on_this(
    program: &build::Program,
    helpers: &[&crate::lambda::SyntheticLambdaHelperCandidate],
    budget: &mut Budget,
) -> Result<std::collections::BTreeSet<(u32, u16)>, StopReason> {
    let mut virtuals: std::collections::BTreeMap<(u32, u16), String> =
        std::collections::BTreeMap::new();
    for helper in helpers
        .iter()
        .filter(|helper| helper.implementation_kind == crate::lambda::REF_INVOKE_VIRTUAL)
    {
        if let Some(name) = helper.name.to_unicode() {
            virtuals.insert((helper.call_site, helper.site_cp), name);
        }
    }
    if virtuals.is_empty() {
        return Ok(std::collections::BTreeSet::new());
    }
    let mut admitted = std::collections::BTreeSet::new();
    let mut stop = None;
    for_each_statement_expression(&program.stmts, &mut |expression| {
        if stop.is_some() {
            return;
        }
        if let Err(error) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(expression.origin.primary().bci()),
        ) {
            stop = Some(error);
            return;
        }
        let crate::ast::ExprKind::Lambda { body, .. } = &expression.kind else {
            return;
        };
        let Some((anchor, name)) = expression
            .origin
            .primary()
            .cp()
            .and_then(|cp| virtuals.get_key_value(&(expression.origin.primary().bci(), cp)))
        else {
            return;
        };
        let forwards = body.expression().is_some_and(|body| {
            matches!(
                &body.kind,
                crate::ast::ExprKind::Call { receiver: Some(receiver), name: call, .. }
                if is_this_receiver(receiver) && call == name
            )
        });
        if forwards {
            admitted.insert(*anchor);
        }
    });
    match stop {
        Some(stop) => Err(stop),
        None => Ok(admitted),
    }
}

/// Applies every decided edit to the caller's retained program, returning the re-emitted body text
/// beside an unmodified re-emission of the same program, and the re-emitted body's own source map.
///
/// The unmodified emission is the adapter's own safety check: the member's current text must
/// still be exactly what this same-run AST writes — a member another projection already rewrote
/// is not a member this channel may re-emit from the same AST, and the adapter keeps such a
/// helper's physical presentation instead.
///
/// The map is the edited program's own anchor table, replayed over the edited emission with the
/// same formatter: a span a later consumer re-spells inside this body can still name the physical
/// instruction it came from, and a donor node spliced in by an inline edit keeps the donor's own
/// anchors. The map is enrichment, never a precondition: a budget that stops the replay leaves the
/// committed texts standing and hands out an empty table, and a caller that needs every span
/// anchors nothing through it.
pub(crate) fn emit_class_source_lambda_member(
    candidate: &ClassSourceLambdaHelperCandidate,
    edits: &[ClassSourceLambdaSiteEdit],
    budget: &mut Budget,
) -> Result<Option<(String, String, SourceMap)>, crate::stop::StopReason> {
    let caller = &candidate.projection;
    if caller.program.ragged || edits.is_empty() {
        return Ok(None);
    }
    let unmodified_quote = unclosed_lambda_quote(&caller.program, &[], budget)?;
    let unmodified_stmts = unmodified_quote
        .as_ref()
        .map(|(statement, _)| std::slice::from_ref(statement))
        .unwrap_or(&caller.program.stmts);
    let unmodified_emitted = emit_for_projection(
        unmodified_stmts,
        &caller.facts,
        caller.declaration.as_ref(),
        Some(&caller.member),
        &[],
        caller.declared_types_cause,
        budget,
    )?;
    let unmodified = unmodified_emitted.text;
    let mut program = caller.program.clone();
    let mut applied = 0;
    for edit in edits {
        applied += usize::from(apply_lambda_site_edit(&mut program.stmts, edit));
    }
    if applied != edits.len() {
        return Ok(None);
    }
    let closed: Vec<_> = edits
        .iter()
        .map(|edit| (edit_site(edit), edit_cp(edit)))
        .collect();
    if unclosed_lambda_quote(&program, &closed, budget)?.is_some() {
        return Ok(None);
    }
    let edited_emitted = emit_for_projection(
        &program.stmts,
        &caller.facts,
        caller.declaration.as_ref(),
        Some(&caller.member),
        &[],
        caller.declared_types_cause,
        budget,
    )?;
    let edited_map = emit_source_map(
        &program.stmts,
        &caller.facts,
        caller.declaration.as_ref(),
        Some(&caller.member),
        SegmentPublication::Whole,
        &edited_emitted,
        caller.declared_types_cause,
        &mut EvidencePhase::new(),
        budget,
    )
    .map(|(map, _)| map)
    .unwrap_or_default();
    Ok(Some((unmodified, edited_emitted.text, edited_map)))
}

/// The public method and the unmodified side of a class edit share this decision. The private
/// candidate may carry a provisional expression, but neither entry may publish its raw name.
fn unclosed_lambda_quote(
    program: &build::Program,
    closed: &[(u32, u16)],
    budget: &mut Budget,
) -> Result<Option<ClosedLambdaReemit>, crate::stop::StopReason> {
    use crate::ast::{ExprKind, Stmt, StmtKind};
    use crate::source_map::{Origin, OriginSet};
    let mut pending: std::collections::BTreeMap<_, _> = program
        .lambdas
        .iter()
        .enumerate()
        .filter(|(_, site)| {
            site.form.is_some()
                && site.unclosed_body_bcis.is_some()
                && !closed.contains(&(site.use_site, site.site_cp))
        })
        .map(|(index, site)| ((site.use_site, site.site_cp), index))
        .collect();
    if pending.is_empty() {
        return Ok(None);
    }
    let mut present = std::collections::BTreeSet::new();
    let mut stop = None;
    for_each_statement_expression(&program.stmts, &mut |expression| {
        if stop.is_some() {
            return;
        }
        if let Err(error) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(expression.origin.primary().bci()),
        ) {
            stop = Some(error);
            return;
        }
        if (matches!(&expression.kind, ExprKind::Lambda { .. })
            || matches!(&expression.kind, ExprKind::MethodReference { name, .. } if name != "new"))
            && let Some(cp) = expression.origin.primary().cp()
        {
            present.insert((expression.origin.primary().bci(), cp));
        }
    });
    if let Some(stop) = stop {
        return Err(stop);
    }
    pending.retain(|key, _| present.contains(key));
    let Some(&first) = pending.values().next() else {
        return Ok(None);
    };
    let site = &program.lambdas[first];
    let bcis = site
        .unclosed_body_bcis
        .as_ref()
        .expect("pending site retains its same-run envelope");
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(bcis.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1),
        Some(site.use_site),
    )?;
    let mut origin = OriginSet::new(Origin::direct(site.use_site).with_cp(site.site_cp));
    for bci in bcis.iter().copied() {
        crate::stop::poll(budget, Some(bci))?;
        if bci != site.use_site {
            origin = origin.plus_derived(Origin::derived(bci));
        }
    }
    let refusals: Vec<_> = pending
        .values()
        .map(|&index| {
            let site = &program.lambdas[index];
            let member = site
                .evidence
                .implementation
                .as_ref()
                .expect("pending site retains its raw target");
            (
                index,
                crate::lambda::LambdaRefusal::of(
                    &member.unclosed_name_refusal(site.use_site, site.site_cp),
                    site.use_site,
                ),
            )
        })
        .collect();
    let reason = format!(
        "{}; the complete same-run method instruction envelope is quoted",
        refusals
            .iter()
            .map(|(_, refusal)| refusal.message.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    );
    Ok(Some((
        Stmt::new(
            StmtKind::Fallback {
                reason,
                bcis: bcis.to_vec(),
            },
            origin,
        ),
        refusals,
    )))
}

fn finalize_lambda_names(
    program: &mut build::Program,
    budget: &mut Budget,
) -> Result<(), crate::stop::StopReason> {
    if let Some((statement, refusals)) = unclosed_lambda_quote(program, &[], budget)? {
        program.stmts = vec![statement];
        program.statements = 1;
        program.ragged = true;
        for (index, refusal) in refusals {
            let site = &mut program.lambdas[index];
            program.lambdas_presented -= 1;
            program.lambda_refusals.push(crate::refusal::Gap::at(
                refusal.code,
                site.use_site,
                refusal.message.clone(),
            ));
            site.form = None;
            site.typed_reference = false;
            site.refusal = Some(refusal);
        }
        // This quote removed the entire public body, including independently legal sites.
        // Their proofs remain in the private class candidate, but the public records must
        // describe this body's actual presentation rather than the discarded provisional AST.
        for site in &mut program.lambdas {
            crate::stop::poll(budget, Some(site.use_site))?;
            if site.form.is_none() {
                continue;
            }
            let refusal = crate::lambda::LambdaRefusal::of(
                &crate::refusal::Refusal::shape(
                    "jre_lambda_enclosing_body_quoted",
                    "the enclosing method is quoted because another source reference has no committed spelling".to_owned(),
                ), site.use_site);
            program.lambdas_presented -= 1;
            program.lambda_refusals.push(crate::refusal::Gap::at(
                refusal.code,
                site.use_site,
                refusal.message.clone(),
            ));
            site.form = None;
            site.typed_reference = false;
            site.refusal = Some(refusal);
        }
        for site in &mut program.accessors {
            crate::stop::poll(budget, Some(site.call_site))?;
            if !site.presented {
                continue;
            }
            let refusal = crate::accessor::AccessorRefusal::of(
                &crate::refusal::Refusal::shape(
                    "jre_accessor_enclosing_body_quoted",
                    "the enclosing method is quoted because a source reference has no committed spelling".to_owned(),
                ), site.call_site);
            program.accessors_presented -= 1;
            program.accessor_refusals.push(crate::refusal::Gap::at(
                refusal.code,
                site.call_site,
                refusal.message.clone(),
            ));
            site.presented = false;
            site.refusal = Some(refusal);
        }
        program.array_constructor_sites.clear();
    }
    Ok(())
}

/// Applies one edit to the lambda expression whose site matches, reporting whether it did.
fn apply_lambda_site_edit(
    statements: &mut [crate::ast::Stmt],
    edit: &ClassSourceLambdaSiteEdit,
) -> bool {
    let mut applied = false;
    for_each_statement_expression_mut(statements, &mut |expression| {
        if applied
            || !matches!(&expression.kind, crate::ast::ExprKind::Lambda { .. })
            || expression.origin.primary().bci() != edit_site(edit)
            || expression.origin.primary().cp() != Some(edit_cp(edit))
        {
            return;
        }
        let crate::ast::ExprKind::Lambda { params, body } = &mut expression.kind else {
            return;
        };
        match edit {
            ClassSourceLambdaSiteEdit::Inline {
                params: new_params,
                body: new_body,
                ..
            } => {
                *params = new_params.clone();
                *body = new_body.clone();
                applied = true;
            }
            ClassSourceLambdaSiteEdit::RenameCall { to, .. } => {
                if let crate::ast::LambdaBody::Expression(body) = &mut *body
                    && let crate::ast::ExprKind::Call { name, .. } = &mut body.kind
                {
                    *name = to.clone();
                    applied = true;
                }
            }
        }
    });
    applied
}

fn edit_site(edit: &ClassSourceLambdaSiteEdit) -> u32 {
    match edit {
        ClassSourceLambdaSiteEdit::Inline { use_site, .. }
        | ClassSourceLambdaSiteEdit::RenameCall { use_site, .. } => *use_site,
    }
}

fn edit_cp(edit: &ClassSourceLambdaSiteEdit) -> u16 {
    match edit {
        ClassSourceLambdaSiteEdit::Inline { site_cp, .. }
        | ClassSourceLambdaSiteEdit::RenameCall { site_cp, .. } => *site_cp,
    }
}

/// Walks every expression of every statement, in a stable order, without mutating anything.
fn for_each_statement_expression<'a>(
    statements: &'a [crate::ast::Stmt],
    visit: &mut dyn FnMut(&'a crate::ast::Expr),
) {
    use crate::ast::StmtKind;
    for statement in statements {
        match &statement.kind {
            StmtKind::Declare { value, .. } => {
                if let Some(value) = value {
                    for_each_expression(value, visit);
                }
            }
            StmtKind::Assign { value, .. } | StmtKind::Expr(value) | StmtKind::Throw { value } => {
                for_each_expression(value, visit)
            }
            StmtKind::Assert { cond, message } => {
                for_each_expression(cond, visit);
                if let Some(message) = message {
                    for_each_expression(message, visit);
                }
            }
            StmtKind::FieldAssign {
                receiver, value, ..
            } => {
                if let Some(receiver) = receiver {
                    for_each_expression(receiver, visit);
                }
                for_each_expression(value, visit);
            }
            StmtKind::IndexAssign {
                array,
                index,
                value,
                ..
            } => {
                for_each_expression(array, visit);
                for_each_expression(index, visit);
                for_each_expression(value, visit);
            }
            StmtKind::ConstructorCall { args, .. } => {
                for arg in args {
                    for_each_expression(arg, visit);
                }
            }
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    for_each_expression(value, visit);
                }
            }
            StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                for_each_expression(cond, visit);
                for_each_statement_expression(then_body, visit);
                for_each_statement_expression(else_body, visit);
            }
            StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
                for_each_expression(cond, visit);
                for_each_statement_expression(body, visit);
            }
            StmtKind::For {
                init,
                cond,
                update,
                body,
                ..
            } => {
                for_each_statement_expression(std::slice::from_ref(init), visit);
                for_each_expression(cond, visit);
                for_each_statement_expression(std::slice::from_ref(update), visit);
                for_each_statement_expression(body, visit);
            }
            StmtKind::ForEach { iterable, body, .. } => {
                for_each_expression(iterable, visit);
                for_each_statement_expression(body, visit);
            }
            StmtKind::Switch { value, arms } => {
                for_each_expression(value, visit);
                for arm in arms {
                    for_each_statement_expression(&arm.body, visit);
                }
            }
            StmtKind::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                for resource in resources {
                    for_each_expression(&resource.value, visit);
                }
                for catch in catches {
                    for_each_statement_expression(&catch.body, visit);
                }
                for_each_statement_expression(body, visit);
                if let Some(body) = finally_body {
                    for_each_statement_expression(body, visit);
                }
            }
            StmtKind::Synchronized { lock, body } => {
                for_each_expression(lock, visit);
                for_each_statement_expression(body, visit);
            }
        }
    }
}

/// Walks one expression and every expression inside it, without mutating anything.
fn for_each_expression<'a>(
    expression: &'a crate::ast::Expr,
    visit: &mut dyn FnMut(&'a crate::ast::Expr),
) {
    use crate::ast::ExprKind;
    visit(expression);
    match &expression.kind {
        ExprKind::Local(_)
        | ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
        ExprKind::LocalAssign { value, .. } => for_each_expression(value, visit),
        ExprKind::ArrayAssign { target, value, .. } => {
            for_each_expression(target, visit);
            for_each_expression(value, visit);
        }
        ExprKind::InstanceOf { value, .. } => for_each_expression(value, visit),
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                for_each_expression(receiver, visit);
            }
            for arg in args {
                for_each_expression(arg, visit);
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                for_each_expression(qualifier, visit);
            }
            for arg in args {
                for_each_expression(arg, visit);
            }
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Expression(body),
            ..
        } => for_each_expression(body, visit),
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Block(stmts),
            ..
        } => for_each_statement_expression(stmts, visit),
        ExprKind::MethodReference { qualifier, .. } => for_each_expression(qualifier, visit),
        ExprKind::Field { receiver, .. } => for_each_expression(receiver, visit),
        ExprKind::ArrayLength { array } => for_each_expression(array, visit),
        ExprKind::Index { array, index } => {
            for_each_expression(array, visit);
            for_each_expression(index, visit);
        }
        ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
            for_each_expression(target, visit)
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for length in lengths {
                for_each_expression(length, visit);
            }
            for initializer in initializers.iter().flatten() {
                for_each_expression(initializer, visit);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            for_each_expression(left, visit);
            for_each_expression(right, visit);
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            for_each_expression(test, visit);
            for_each_expression(when_true, visit);
            for_each_expression(when_false, visit);
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            for_each_expression(selector, visit);
            for arm in arms {
                for_each_expression(&arm.value, visit);
            }
            for_each_expression(default, visit);
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            for_each_expression(selector, visit);
            for expression in arms.iter().flat_map(|arm| arm.expressions()) {
                for_each_expression(expression, visit);
            }
            if let Some(default) = default {
                for_each_expression(default, visit);
            }
        }
        ExprKind::Concat { parts } => {
            for part in parts {
                for_each_expression(&part.value, visit);
            }
        }
        ExprKind::Cast { value, .. } => for_each_expression(value, visit),
        ExprKind::Not { value } | ExprKind::Neg { value } => for_each_expression(value, visit),
    }
}

/// Walks every expression of every statement, mutably, in the same stable order as the read-only
/// walk so a located site and an edited site are the same node.
fn for_each_statement_expression_mut(
    statements: &mut [crate::ast::Stmt],
    visit: &mut dyn FnMut(&mut crate::ast::Expr),
) {
    use crate::ast::StmtKind;
    for statement in statements {
        match &mut statement.kind {
            StmtKind::Declare { value, .. } => {
                if let Some(value) = value {
                    for_each_expression_mut(value, visit);
                }
            }
            StmtKind::Assign { value, .. } | StmtKind::Expr(value) | StmtKind::Throw { value } => {
                for_each_expression_mut(value, visit)
            }
            StmtKind::Assert { cond, message } => {
                for_each_expression_mut(cond, visit);
                if let Some(message) = message {
                    for_each_expression_mut(message, visit);
                }
            }
            StmtKind::FieldAssign {
                receiver, value, ..
            } => {
                if let Some(receiver) = receiver {
                    for_each_expression_mut(receiver, visit);
                }
                for_each_expression_mut(value, visit);
            }
            StmtKind::IndexAssign {
                array,
                index,
                value,
                ..
            } => {
                for_each_expression_mut(array, visit);
                for_each_expression_mut(index, visit);
                for_each_expression_mut(value, visit);
            }
            StmtKind::ConstructorCall { args, .. } => {
                for arg in args {
                    for_each_expression_mut(arg, visit);
                }
            }
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    for_each_expression_mut(value, visit);
                }
            }
            StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                for_each_expression_mut(cond, visit);
                for_each_statement_expression_mut(then_body, visit);
                for_each_statement_expression_mut(else_body, visit);
            }
            StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
                for_each_expression_mut(cond, visit);
                for_each_statement_expression_mut(body, visit);
            }
            StmtKind::For {
                init,
                cond,
                update,
                body,
                ..
            } => {
                for_each_statement_expression_mut(std::slice::from_mut(init), visit);
                for_each_expression_mut(cond, visit);
                for_each_statement_expression_mut(std::slice::from_mut(update), visit);
                for_each_statement_expression_mut(body, visit);
            }
            StmtKind::ForEach { iterable, body, .. } => {
                for_each_expression_mut(iterable, visit);
                for_each_statement_expression_mut(body, visit);
            }
            StmtKind::Switch { value, arms } => {
                for_each_expression_mut(value, visit);
                for arm in arms {
                    for_each_statement_expression_mut(&mut arm.body, visit);
                }
            }
            StmtKind::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                for resource in resources {
                    for_each_expression_mut(&mut resource.value, visit);
                }
                for catch in catches {
                    for_each_statement_expression_mut(&mut catch.body, visit);
                }
                for_each_statement_expression_mut(body, visit);
                if let Some(body) = finally_body {
                    for_each_statement_expression_mut(body, visit);
                }
            }
            StmtKind::Synchronized { lock, body } => {
                for_each_expression_mut(lock, visit);
                for_each_statement_expression_mut(body, visit);
            }
        }
    }
}

/// Walks one expression and every expression inside it, mutably.
fn for_each_expression_mut(
    expression: &mut crate::ast::Expr,
    visit: &mut dyn FnMut(&mut crate::ast::Expr),
) {
    use crate::ast::ExprKind;
    visit(expression);
    match &mut expression.kind {
        ExprKind::Local(_)
        | ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
        ExprKind::LocalAssign { value, .. } => for_each_expression_mut(value, visit),
        ExprKind::ArrayAssign { target, value, .. } => {
            for_each_expression_mut(target, visit);
            for_each_expression_mut(value, visit);
        }
        ExprKind::InstanceOf { value, .. } => for_each_expression_mut(value, visit),
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                for_each_expression_mut(receiver, visit);
            }
            for arg in args {
                for_each_expression_mut(arg, visit);
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                for_each_expression_mut(qualifier, visit);
            }
            for arg in args {
                for_each_expression_mut(arg, visit);
            }
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Expression(body),
            ..
        } => for_each_expression_mut(body, visit),
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Block(stmts),
            ..
        } => for_each_statement_expression_mut(stmts, visit),
        ExprKind::MethodReference { qualifier, .. } => for_each_expression_mut(qualifier, visit),
        ExprKind::Field { receiver, .. } => for_each_expression_mut(receiver, visit),
        ExprKind::ArrayLength { array } => for_each_expression_mut(array, visit),
        ExprKind::Index { array, index } => {
            for_each_expression_mut(array, visit);
            for_each_expression_mut(index, visit);
        }
        ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
            for_each_expression_mut(target, visit)
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for length in lengths {
                for_each_expression_mut(length, visit);
            }
            for initializer in initializers.iter_mut().flatten() {
                for_each_expression_mut(initializer, visit);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            for_each_expression_mut(left, visit);
            for_each_expression_mut(right, visit);
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            for_each_expression_mut(test, visit);
            for_each_expression_mut(when_true, visit);
            for_each_expression_mut(when_false, visit);
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            for_each_expression_mut(selector, visit);
            for arm in arms {
                for_each_expression_mut(&mut arm.value, visit);
            }
            for_each_expression_mut(default, visit);
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            for_each_expression_mut(selector, visit);
            for expression in arms.iter_mut().flat_map(|arm| arm.expressions_mut()) {
                for_each_expression_mut(expression, visit);
            }
            if let Some(default) = default {
                for_each_expression_mut(default, visit);
            }
        }
        ExprKind::Concat { parts } => {
            for part in parts {
                for_each_expression_mut(&mut part.value, visit);
            }
        }
        ExprKind::Cast { value, .. } => for_each_expression_mut(value, visit),
        ExprKind::Not { value } | ExprKind::Neg { value } => for_each_expression_mut(value, visit),
    }
}

/// Recursive walks over a retained companion stay safely shallow for this proof.
const MAX_LAMBDA_HELPER_AST_NODES: u64 = 256;

/// A count of AST nodes can coincide with Code instructions while dropping an effect or opcode.
/// The lambda proof therefore requires exact set equality between the helper's physical BCIs and
/// every anchor its complete AST claims — each statement of its body and every expression they
/// hold — counting only the anchors that are the helper's own or name no member: an anchor that
/// names another physical method is not a claim about this body, whatever BCI it carries.
fn lambda_helper_instruction_coverage(helper: &ClassSourceMethodAstSource) -> bool {
    fn collect(
        origin: &OriginSet,
        helper: &PhysicalMethodId,
        anchors: &mut std::collections::BTreeSet<u32>,
    ) {
        let owned =
            |method: Option<&PhysicalMethodId>| method.is_none_or(|method| method == helper);
        if owned(origin.primary().method()) {
            anchors.insert(origin.primary().bci());
        }
        for derived in origin.derived() {
            if owned(derived.method()) {
                anchors.insert(derived.bci());
            }
        }
    }
    let mut ast_anchors = std::collections::BTreeSet::new();
    let complete = for_each_statement_parts(&helper.program.stmts, &mut |part| {
        match part {
            StatementPart::Statement(statement) => {
                collect(&statement.origin, &helper.member, &mut ast_anchors);
            }
            StatementPart::Expression(expression) => {
                let mut expression = expression.clone();
                for_each_expression_mut(&mut expression, &mut |node| {
                    collect(&node.origin, &helper.member, &mut ast_anchors);
                });
            }
        }
        Ok(())
    })
    .is_ok();
    let physical_bcis: std::collections::BTreeSet<_> =
        helper.instruction_bcis.iter().copied().collect();
    complete
        && !physical_bcis.is_empty()
        && physical_bcis.len() == helper.instruction_bcis.len()
        && physical_bcis == ast_anchors
        && helper.instruction_bcis.len() == helper.instruction_count
}

impl<'a> CallerPreviewRequest<'a> {
    /// One request over one payload, one fact set and one profile, with no member table.
    ///
    /// The evidence selection is [`RecoveryEvidenceRequest::essential`]: the ordinary recovery, which
    /// delivers the necessary results and materializes no optional detail record. A caller that
    /// wants detail states it with [`RecoveryRequest::with_evidence`].
    pub fn new(
        ir: &'a MethodIr,
        facts: &'a RecoveryFacts,
        source_target: SourceTarget,
        runtime_profile: jarde_reader::view::RuntimeProfile,
    ) -> Self {
        Self {
            ir,
            facts,
            source_target,
            runtime_profile,
            members: None,
            member_inner_targets: &[],
            static_member_target: None,
            typed_functional_target: None,
            interface_super_calls: &[],
            reference_overload_calls: &[],
            reference_relations: &[],
            declared_types: None,
            declared_types_cause: None,
            superclass_field_writes: &[],
            captured_outer_reads: &[],
            outer_super_calls: &[],
            record_pattern_targets: &[],
            sealed_selectors: &[],
            direct_super_init_calls: &[],
            pool_spelled_members: false,
            evidence: RecoveryEvidenceRequest::essential(),
            subject: None,
            projection_types: &[],
        }
    }

    /// Supply proved Java `record` target metadata for Java 21 record-pattern switch recovery.
    pub fn with_record_pattern_targets(mut self, targets: &'a [RecordPatternTargetInput]) -> Self {
        self.record_pattern_targets = targets;
        self
    }

    /// Supply proved Java `sealed` selector metadata for Java 21 exhaustive switch recovery.
    pub fn with_sealed_selectors(mut self, selectors: &'a [SealedSelectorInput]) -> Self {
        self.sealed_selectors = selectors;
        self
    }

    /// Request a same-write origin index for a class projection. No AST is retained by this flag.
    #[doc(hidden)]
    pub fn with_projection_types(mut self, types: &'a [&'a [u8]]) -> Self {
        self.projection_types = types;
        self
    }

    /// The same request, under a presentation that keeps member classes pool-spelled: the flag
    /// that makes the build refuse structural-reflection reads over such literals (see the field's
    /// own contract).
    pub fn with_pool_spelled_members(mut self, pool_spelled: bool) -> Self {
        self.pool_spelled_members = pool_spelled;
        self
    }

    /// The same request, with the class's other members: the evidence a synthetic accessor call site
    /// is decided from (P3 2.2, A12).
    pub fn with_members(mut self, members: &'a ClassMembers) -> Self {
        self.members = Some(members);
        self
    }

    /// Supply member target assertions; this setter authenticates no relation or constructor.
    pub(crate) fn with_member_inner_targets(
        mut self,
        targets: &'a [MemberInnerTargetInput],
    ) -> Self {
        self.member_inner_targets = targets;
        self
    }

    pub(crate) fn with_static_member_target(mut self, target: &'a StaticMemberTargetInput) -> Self {
        self.static_member_target = Some(target);
        self
    }

    pub(crate) fn with_typed_functional_target(mut self, target: FunctionalTargetInput) -> Self {
        self.typed_functional_target = Some(target);
        self
    }

    /// Supply interface-special target assertions, without granting read provenance.
    pub fn with_interface_super_calls(mut self, calls: &'a [InterfaceSuperCallInput]) -> Self {
        self.interface_super_calls = calls;
        self
    }

    /// Supply invocation-site source widening assertions.
    pub(crate) fn with_reference_overload_calls(
        mut self,
        calls: &'a [ReferenceOverloadCallInput],
    ) -> Self {
        self.reference_overload_calls = calls;
        self
    }

    /// Supply exact invocation/store widening assertions; no headers are read here.
    pub(crate) fn with_reference_relations(
        mut self,
        widenings: &'a [ReferenceRelationInput],
    ) -> Self {
        self.reference_relations = widenings;
        self
    }

    pub(crate) fn with_declared_types(mut self, types: &'a DeclaredGenericTypes) -> Self {
        self.declared_types = Some(types);
        self
    }

    /// The same request, stating which non-`Found` arena fact stands behind the absent declared
    /// source types. The presentation may spell this cause in the artifact's own comment lines;
    /// it authenticates no fact and grants no read provenance.
    pub(crate) fn with_declared_types_cause(mut self, cause: DeclaredTypesCause) -> Self {
        self.declared_types_cause = Some(cause);
        self
    }

    /// Supply superclass field declaration assertions.
    pub(crate) fn with_superclass_field_writes(
        mut self,
        writes: &'a [SuperclassFieldWriteInput],
    ) -> Self {
        self.superclass_field_writes = writes;
        self
    }

    /// Supply child capture-read assertions; constructor claims are not authenticated here.
    pub fn with_captured_outer_reads(mut self, reads: &'a [CapturedOuterReadInput]) -> Self {
        self.captured_outer_reads = reads;
        self
    }

    /// Supply outer-super bridge call assertions.
    pub(crate) fn with_outer_super_calls(mut self, calls: &'a [OuterSuperCallInput]) -> Self {
        self.outer_super_calls = calls;
        self
    }

    /// Supply proved direct-superclass `<init>` call contracts.
    pub(crate) fn with_direct_super_init_calls(
        mut self,
        calls: &'a [DirectSuperInitCallInput],
    ) -> Self {
        self.direct_super_init_calls = calls;
        self
    }

    /// The same request, selecting the optional evidence this run materializes.
    ///
    /// The selection is the caller's own statement and is echoed in the report beside what each
    /// category really delivered ([`RecoveryReport::evidence`]); it is never a second way to ask for
    /// a different *decision*.
    pub fn with_evidence(mut self, evidence: RecoveryEvidenceRequest) -> Self {
        self.evidence = evidence;
        self
    }

    /// Attach a caller-supplied subject label. This does not validate facts or authorize a
    /// trusted binding. Public Java recovery stays unbound even when this label is supplied.
    pub fn with_subject(mut self, subject: ArtifactSubject) -> Self {
        self.subject = Some(subject);
        self
    }
}

/// A [`CallerPreviewRequest`] checked against the immutable analysis whose payload it presents.
///
/// [`Self::try_from_analysis`] is the only constructor. It states that the request's payload is
/// that analysis' own, that its runtime profile is the analyzed environment's, that a stated
/// subject names the same physical method and environment, that a supplied member table belongs
/// to the same physical class, and that the declaration facts agree with the same-read method and
/// class declaration. A disagreement is the typed refusal `jre_recovery_inputs_inconsistent`.
///
/// The check states consistency and nothing more. It reads no class, proves no fact and issues no
/// artifact binding: a report recovered through this wrapper still states
/// [`RecoveryInputOrigin::CallerSupplied`], and only the read-owning Engine adapter states
/// `SelectedReads` for the facts it read itself.
#[derive(Clone, Debug)]
pub struct VerifiedRecoveryRequest<'a> {
    request: CallerPreviewRequest<'a>,
}

impl<'a> VerifiedRecoveryRequest<'a> {
    /// Check a caller preview request against the analysis it claims to present, and take it over
    /// as the verified request. No class is read: the check compares the request with the
    /// analysis' own report, payload identity and declaration facts.
    pub fn try_from_analysis(
        analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
        request: CallerPreviewRequest<'a>,
    ) -> Result<Self, jarde_reader::error::Error> {
        let report = analysis.report();
        let contradiction = if !std::ptr::eq(request.ir, analysis.ir()) {
            Some("the payload belongs to another analysis")
        } else if request.runtime_profile != report.environment_identity.runtime.profile {
            Some("the recovery runtime differs from the analyzed environment")
        } else if request.subject.as_ref().is_some_and(|subject| {
            subject.method() != &report.method
                || subject.environment() != &report.environment_identity
        }) {
            Some("the subject differs from the physical analysis and environment")
        } else if request.members.is_some_and(|members| {
            request.ir.declaration().is_none_or(|declaration| {
                members.raw_owner() != declaration.class_name()
                    || members.members().iter().any(|member| {
                        member.identity().owner != report.method.owner
                            || member.raw_owner() != members.raw_owner()
                    })
            })
        }) {
            Some("the supplied member table has no matching physical class declaration")
        } else if let Some(declaration) = request.ir.declaration() {
            let method = request.facts.method();
            let class = method.declaring_class();
            if declaration.identity() != &report.method
                || method.raw_name() != declaration.name()
                || method.raw_descriptor() != declaration.descriptor()
                || method.parameters() != declaration.parameter_slots()
                || method.access_flags() != Some(declaration.access_flags())
                || class.is_none_or(|class| {
                    class.raw_name() != declaration.class_name()
                        || class.access_flags() != declaration.class_access_flags()
                        || class.inner_classes() != declaration.inner_classes()
                })
            {
                Some(
                    "the recovery declaration facts differ from the same-read method/class declaration",
                )
            } else {
                None
            }
        } else {
            None
        };
        match contradiction {
            Some(message) => Err(jarde_reader::error::Error::unsupported(
                "jre_recovery_inputs_inconsistent",
                message,
            )),
            None => Ok(Self { request }),
        }
    }

    /// The checked request, exactly as its caller supplied it.
    pub fn preview(&self) -> &CallerPreviewRequest<'a> {
        &self.request
    }

    /// Recover the method body under the checked request.
    ///
    /// The run is the ordinary recovery kernel over the checked request. A publication gate, when
    /// supplied, decides only whether the committed text is published: this entry attaches no
    /// binding of its own, and the report states `CallerSupplied` whatever the gate answers.
    pub fn recover_method_verified(
        &self,
        budget: &mut Budget,
        gate: Option<EvidenceGate<'_>>,
    ) -> RecoveryReport {
        recover_inner(&self.request, budget, None, gate)
    }

    /// The same recovery for the class-source assembler, with same-run class-source sidecars.
    ///
    /// The class-candidate counterpart of [`Self::recover_method_verified`]: one kernel, one
    /// checked request, and the candidates the collector proved for the class consumer.
    pub(crate) fn recover_class(
        &self,
        budget: &mut Budget,
        options: ClassSourceOptions,
        gate: Option<EvidenceGate<'_>>,
    ) -> ClassSourceRecovery {
        recover_class_source_inner(&self.request, budget, options, gate)
    }
}

/// Whether the run produced an artifact or stopped before it had one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryOutcome {
    /// The artifact is in [`RecoveryReport::text`], and its positions are in
    /// [`RecoveryReport::source_map`].
    Produced,
    /// Nothing was produced; the reason says what refused and where.
    Stopped(StopReason),
}

impl RecoveryOutcome {
    /// Whether the run produced an artifact.
    pub fn produced(&self) -> bool {
        matches!(self, Self::Produced)
    }

    /// The stop, when the run stopped.
    pub fn stop(&self) -> Option<&StopReason> {
        match self {
            Self::Produced => None,
            Self::Stopped(reason) => Some(reason),
        }
    }
}

/// What a report's artifact holds: whether the run stopped without one, delivered explanation alone,
/// or delivered Java statements.
///
/// This is the answer to "does the artifact hold anything a caller can call code", and it is
/// deliberately the *only* answer to it — not a second quality plane and not a recovery measure. It
/// is read from the committed structure (the statements the emitter wrote, in `crate::emit`) and
/// never from [`RecoveryReport::text`]: no comment is stripped, no token is counted, and no caller
/// has to parse the artifact to learn this. A statement is a declaration, an assignment, a call, a
/// constructor call, a `return` or a control-flow statement; a wrapper line, a brace, a fallback's
/// reason and its bytecode indexes are not.
///
/// Two shapes keep the classification honest in both directions: `return;` alone is
/// `ContainsStatements`, and `if (arg0) {}` is `ContainsStatements` too (its condition is
/// evaluated), while neither of them raises `quality` or becomes a claim about the rest of the body.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryContent {
    /// The run stopped before an artifact was committed, so there is no content to describe: the
    /// text and the segment table are empty, as the stop contract states.
    NotProduced,
    /// An artifact was delivered and it holds no statement: what it says is the envelope, the
    /// reasons and the quoted bytecode of the regions the run refused.
    ExplanationOnly,
    /// The artifact holds at least one statement the emitter wrote as Java.
    ContainsStatements,
}

/// What one recovered region is, stated so that a reader can check the run's own claim about it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RegionRecord {
    /// The BCI the region starts at.
    pub bci: u32,
    /// Whether every block of the region was presented as Java structure.
    pub structured: bool,
    /// The BCIs of the blocks the region claims, in method order.
    pub blocks: Vec<u32>,
    /// The fallback's diagnostic code, when it has one.
    pub code: Option<&'static str>,
    /// The fallback's message, when it has one.
    pub message: Option<String>,
    /// The rule that produced this record: the pass that claimed the region, or the pass whose
    /// declared precondition refused it. `None` when no registered rule is answerable for it (a
    /// whole-body refusal the walk itself states) — never a borrowed rule name.
    pub rule: Option<RuleVersion>,
}

/// Minimal same-run decisions consumed by class projections, captured before optional evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ProjectionProof {
    origins: Vec<crate::source_map::Segment>,
    allocations: Vec<NewRecord>,
    declaration_presented: bool,
    structured_regions: bool,
    has_own_origin: bool,
    #[cfg(any(test, feature = "test-support"))]
    observation: crate::observation::Token,
}

/// Who supplied the semantic inputs, independently of syntax quality or equivalence.
/// Public Java entries always state `CallerSupplied`; the read-owning Engine adapter states
/// `SelectedReads` for its private read/proof path, including a stop before presentation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryInputOrigin {
    CallerSupplied,
    SelectedReads,
}

/// The result of one recovery run: one artifact, or the reason there is none.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RecoveryReport {
    /// Provenance of the inputs, not a claim of semantic equivalence.
    pub input_origin: RecoveryInputOrigin,
    /// The method this report is about, as its facts state it.
    pub method: String,
    /// The recovery profile this run was presented under, echoed from the request.
    pub source_target: SourceTarget,
    /// Runtime API selection, independent of the output language.
    pub runtime_profile: jarde_reader::view::RuntimeProfile,
    /// Every rule that produced a region of this method, each once, in the order it first did —
    /// how "which rule produced this output" is answered by the run's own record.
    pub rules: Vec<RuleVersion>,
    /// What the artifact is made of.
    pub representation: Representation,
    /// How strong the recovered structure is.
    pub quality: Quality,
    /// Whether the text is claimed to be Java syntax.
    pub syntax_status: SyntaxStatus,
    /// Whether the text was ever compiled; never, in this slice.
    pub compile_status: CompileStatus,
    /// What semantic evidence applies to the artifact.
    pub semantic_validation: SemanticValidation,
    /// Whether the artifact was verified; never, in this slice.
    pub verification: VerificationStatus,
    /// The execution of *this* run, in the vocabulary the fact layer already states.
    pub execution: ExecutionReport,
    /// Whether the run produced an artifact or stopped.
    pub outcome: RecoveryOutcome,
    /// What the delivered artifact holds, read from the committed structure. `Produced` says only
    /// that an artifact was delivered; this says whether any statement is in it — and says nothing
    /// about completeness, compilability or semantic equivalence, which the planes above state for
    /// themselves.
    pub content: RecoveryContent,
    /// The Java text, empty when the run stopped.
    pub text: String,
    /// The segment table of [`Self::text`], empty when the run stopped.
    pub source_map: SourceMap,
    /// Same-run necessary proof. It is never public evidence or part of serialized reports.
    #[serde(skip)]
    projection_proof: Option<ProjectionProof>,
    /// Every region the run recovered, in method order.
    pub regions: Vec<RegionRecord>,
    /// Every `invokedynamic` site of the body, in BCI order, with the bootstrap, SAM, implementation
    /// and capture evidence behind it and what the run did with it (P3 2.1, A04). A site appears
    /// whether it was presented as a lambda or refused and left as bytecode: the refusals are part
    /// of the answer, not an absence from it.
    pub lambdas: Vec<LambdaRecord>,
    /// Every concatenation chain candidate of the body, in BCI order, with the class it built, every
    /// `append` it called and whether it was presented (P3 2.2). A refused candidate is part of the
    /// answer too: it names the link of the verification that failed.
    pub concats: Vec<ConcatRecord>,
    /// Every synthetic accessor call site of the body, in BCI order, with the member the call named,
    /// the flags the class declared, the field its body accesses and whether the call site was
    /// presented as that field (P3 2.2, A12).
    pub accessors: Vec<AccessorRecord>,
    /// The `bridge@1` rule's verdict for this very method, when the member is declared a bridge or
    /// its body is the forward a bridge is written as (P3 2.2). Empty for every other body: an
    /// ordinary member is not a bridge question.
    pub bridges: Vec<BridgeRecord>,
    /// Every construction site of the body, in BCI order, with the class it allocates, the
    /// constructor it calls and the BCIs of its arguments (P3 2.3, `new@1`). A refused candidate is
    /// part of the answer: it names the link of the verification that failed. This is also the rule
    /// that presents a local, anonymous or inner class's **use** — the class's own name is the one
    /// the pool spells — while the nesting relation itself is a class-level fact this run does not
    /// hold and never claims.
    pub news: Vec<NewRecord>,
    /// Every field instruction of the body, in BCI order, with the member each names and whether it
    /// was presented as a field access (P3 2.3, `field@1`).
    pub fields: Vec<FieldRecord>,
    /// Every dispatch-table read of the body, in BCI order (P3 2.3, `enumswitch@1`). What the record
    /// deliberately does not state is a mapping to enum constants: that is the enum class's own
    /// declaration, which this run never read.
    pub enum_switches: Vec<EnumSwitchRecord>,
    /// The body's constructor prologue, when the body is an instance initializer (P3 2.3, `init@1`).
    /// `None` for every body that is not one.
    pub init: Option<InitRecord>,
    /// What the run read of the member's declaration, and therefore what the artifact's envelope
    /// states (P3 2.3, `declaration@1`). Present for every produced artifact: every body has a
    /// declaration, and a run that cannot read one records the fact it was missing. `None` only when
    /// the run stopped before it read anything.
    pub declaration: Option<DeclarationRecord>,
    /// Every fallback the run had to keep, with its code.
    pub fallbacks: Vec<&'static str>,
    /// The evidence selection this run was presented under, and what each category delivered
    /// (change `add-demand-driven-core-results`, D1).
    ///
    /// The status list is fixed-size — one entry per category, whatever the selection was — and it is
    /// the answer to "was this asked for, and did it arrive", which no empty `Vec` and no `None` can
    /// give on its own. It is checked against this report's own payload before the run returns.
    pub evidence: RecoveryEvidence,
    /// What this run states about the artifact it committed, and about the artifact its request
    /// named as `expected_artifact` (change `add-demand-driven-core-results`, D3').
    ///
    /// The two halves are [`RecoveryArtifact::binding`] — the contract facts of this run's own
    /// artifact, which a caller keeps to explain this very text later — and
    /// [`RecoveryArtifact::agreement`] — what the run decided about the text the request named: no
    /// expectation (`NotStated`), this artifact (`Agreed`, the only verdict that attaches the
    /// selected evidence), a different one (`Mismatched`, stated dimension by dimension) or nothing
    /// to compare (`Unverifiable`). A mismatch never re-points the evidence at the caller's text and
    /// never deletes this run's own artifact.
    pub artifact: RecoveryArtifact,
    /// The names the presentation decided, when the run reached the naming step.
    pub aliased_names: Vec<crate::names::RenderedName>,
    /// Read-only proof-obligation observations materialized only when
    /// [`RecoveryEvidenceKind::ProofObligations`] is selected (JV-D).
    pub proof_obligations: Vec<ProofObligationRecord>,
    /// The same naming table's whole parameter spellings for a class-source declaration.
    /// This handoff is not serialized as recovery evidence.
    #[serde(skip)]
    pub parameter_names: Vec<Option<String>>,
    /// What the run states about itself, in the fact layer's diagnostic vocabulary.
    pub diagnostics: Vec<Diagnostic>,
}

impl RecoveryReport {
    /// Necessary same-write origins; an unrequested or stopped proof supplies none.
    pub(crate) fn projection_origins(&self) -> &[crate::source_map::Segment] {
        self.projection_proof
            .as_ref()
            .map_or(&[], |proof| &proof.origins)
    }
    pub(crate) fn apply_enum_switch_projection(
        &mut self,
        text: String,
        source_map: Option<(SourceMap, Materialized)>,
        origins: Vec<crate::source_map::Segment>,
        has_own_origin: bool,
    ) {
        self.text = text;
        if let Some((map, reached)) = source_map {
            self.source_map = map;
            self.evidence
                .materialized(RecoveryEvidenceKind::SourceMap, reached);
        }
        if let Some(proof) = self.projection_proof.as_mut() {
            proof.origins = origins;
            proof.has_own_origin = has_own_origin;
        }
    }
    #[doc(hidden)]
    pub fn projection_has_own_origin(&self) -> bool {
        self.projection_proof
            .as_ref()
            .is_some_and(|proof| proof.has_own_origin)
    }
    /// Accepted allocation facts for the exact supplied class targets, independent of RuleDetails.
    pub(crate) fn projection_allocations(&self) -> &[NewRecord] {
        self.projection_proof
            .as_ref()
            .map_or(&[], |proof| &proof.allocations)
    }
    pub(crate) fn projection_declaration_presented(&self) -> bool {
        self.projection_proof
            .as_ref()
            .is_some_and(|proof| proof.declaration_presented)
    }
    pub(crate) fn projection_regions_structured(&self) -> bool {
        self.projection_proof
            .as_ref()
            .is_some_and(|proof| proof.structured_regions)
    }

    /// Whether the artifact is Java text this run wrote.
    pub fn produced(&self) -> bool {
        self.outcome.produced()
    }

    /// The stop reason, when the run stopped.
    pub fn stop(&self) -> Option<&StopReason> {
        self.outcome.stop()
    }

    /// The text one bytecode index reached, in writing order — the question the segment table
    /// answers and the one 3.2 grows on.
    pub fn text_of_bci(&self, bci: u32) -> Vec<&str> {
        self.source_map.text_of_bci(&self.text, bci)
    }

    /// States that the entry which performed this run's read materialized `ReadDetails` beside this
    /// report (change `add-demand-driven-core-results`, D3).
    ///
    /// `ReadDetails` is the one category this layer does not build: the read evidence belongs to the
    /// entry that performed the read and is published beside the report — `RecoveredMethod::callees`
    /// for the facade — so the entry states what it published here, and the list stays the report's
    /// own fixed-size statement about every category.
    ///
    /// The read is one step: an entry that published it published all of it, so the category is
    /// [`EvidenceState::Complete`], and a read that named no member at all is a legal *empty*
    /// complete result for the same reason an empty region table is. An entry that did not publish
    /// it — the run stopped before the read was materialized, or the selection was refused — states
    /// nothing here, and the category stays [`EvidenceState::NotPerformed`].
    pub fn read_details_materialized(&mut self) {
        self.evidence.delivered(RecoveryEvidenceKind::ReadDetails);
    }

    /// Rewrites [`Self::text`] with proof-preserving, import-free method-level ergonomic rules and
    /// synchronizes [`Self::artifact`]'s binding (`text_bytes` and `text_digest`) when present.
    ///
    /// Stopped runs (which carry no produced artifact) are left untouched. Callers must not invoke
    /// this on a report carrying a materialized canonical [`Self::source_map`].
    pub fn apply_ergonomic_method_style(&mut self) {
        if !self.produced() {
            return;
        }
        self.text = crate::format_ergonomic_method(&self.text);
        self.artifact.rebind_text(&self.text);
    }
}

/// Recovers one method's body.
///
/// The run is charged to the caller's budget: blocks and statements to `IrItems`, the region walk to
/// `AnalysisSteps`, the text to `OutputBytes`. Every charge happens before the work it pays for, so a
/// refusal leaves no work half done — see [`crate::stop`].
pub fn recover(request: &RecoveryRequest<'_>, budget: &mut Budget) -> RecoveryReport {
    recover_with_evidence_gate(request, budget, None)
}

/// Permit an adapter to suppress optional evidence at the source-commit boundary.
/// The callback receives the exact committed text and semantic input identity. It grants no
/// provenance: this entry still returns caller-supplied inputs with no artifact binding.
#[doc(hidden)]
pub type EvidenceGate<'a> = &'a mut dyn FnMut(&str, crate::ArtifactConfiguration) -> bool;
type ClosedLambdaReemit = (crate::ast::Stmt, Vec<(usize, crate::lambda::LambdaRefusal)>);
type GenericVoidUnreadSlots = (
    Vec<u16>,
    Vec<(u16, u32)>,
    Vec<GenericVoidParameterReceiverCall>,
);

pub fn recover_with_evidence_gate(
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
    gate: Option<EvidenceGate<'_>>,
) -> RecoveryReport {
    recover_inner(request, budget, None, gate)
}

/// Collect unused physical parameter slots from one complete void body. Code, SSA
/// and effects must agree on every instruction and local access before a slot can be called unread.
fn generic_void_unread_parameter_slots(
    code: &jarde_reader::classfile::MethodCodeFacts,
    ssa: &SsaTable,
    operations: &Operations,
    parameter_slots: &std::collections::BTreeSet<u16>,
    budget: &mut Budget,
) -> Result<Option<GenericVoidUnreadSlots>, StopReason> {
    generic_void_unread_parameter_slots_with_scope(
        code,
        ssa,
        operations,
        parameter_slots,
        None,
        budget,
    )
}

/// Returns the value occupying an instance invocation's receiver operand, using the descriptor to
/// close the consumed operands. Stack depths are relative to the bottom of the live operand stack,
/// so the receiver need not be `Stack(0)` when an unrelated value remains below the call operands.
fn generic_void_invoke_receiver_value(
    opcode: u8,
    target: &crate::facts::CallTarget,
    reads: &[(Slot, jarde_jvm::method_ir::ValueId)],
    budget: &mut Budget,
    bci: u32,
) -> Result<Option<jarde_jvm::method_ir::ValueId>, crate::stop::StopReason> {
    crate::stop::poll(budget, Some(bci))?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(reads.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(target.descriptor().len()).unwrap_or(u64::MAX))
            .saturating_add(1),
        Some(bci),
    )?;
    if !class_source_invoke_opcode_matches_target(opcode, target) || opcode == 0xb8 {
        return Ok(None);
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(target.descriptor().len()).unwrap_or(u64::MAX),
        Some(bci),
    )?;
    let Ok(descriptor) =
        descriptor_facts(target.raw_descriptor().0.as_slice(), DescriptorKind::Method)
    else {
        return Ok(None);
    };
    if reads.len() != descriptor.parameters().len().saturating_add(1) {
        return Ok(None);
    }

    let mut receiver = None;
    let mut minimum_depth = None;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(reads.len()).unwrap_or(u64::MAX),
        Some(bci),
    )?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(
            reads
                .len()
                .saturating_mul(log2_upper_bound(reads.len()).saturating_add(1)),
        )
        .unwrap_or(u64::MAX),
        Some(bci),
    )?;
    let mut depths = std::collections::BTreeSet::new();
    for (slot, value) in reads {
        crate::stop::poll(budget, Some(bci))?;
        let Slot::Stack(depth) = slot else {
            return Ok(None);
        };
        if !depths.insert(*depth) {
            return Ok(None);
        }
        if minimum_depth.is_none_or(|previous| *depth < previous) {
            minimum_depth = Some(*depth);
            receiver = Some(*value);
        }
    }
    Ok(receiver)
}

fn generic_void_unread_parameter_slots_with_scope(
    code: &jarde_reader::classfile::MethodCodeFacts,
    ssa: &SsaTable,
    operations: &Operations,
    parameter_slots: &std::collections::BTreeSet<u16>,
    try_scope: Option<&crate::region::OrdinaryTryListScope>,
    budget: &mut Budget,
) -> Result<Option<GenericVoidUnreadSlots>, StopReason> {
    let effects = ssa.effects().instructions();
    let code_instructions = &code.instructions;
    let code_operands = code.operands();
    let mut operations_len = 0usize;
    for (bci, _) in operations.iter() {
        crate::stop::poll(budget, Some(*bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(*bci),
        )?;
        operations_len = operations_len.saturating_add(1);
    }
    let exception_rows_match = match try_scope {
        None => code.exception_handler_count == 0 && code.exception_handlers.is_empty(),
        Some(scope) => {
            code.exception_handler_count == 1
                && matches!(code.exception_handlers.as_slice(), [row]
                if row.ordinal == scope.ordinal
                    && row.start_bci == scope.start_bci
                    && row.end_bci == scope.end_bci
                    && row.handler_bci == scope.handler_bci
                    && row.catch_type_index == Some(scope.catch_type_index))
        }
    };
    if ssa.blocks().is_empty()
        || code.stopped_at.is_some()
        || !exception_rows_match
        || code_operands.len() != code_instructions.len()
        || effects.len() != code_instructions.len()
        || operations_len != code_instructions.len()
    {
        return Ok(None);
    }

    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(
            code_instructions
                .len()
                .saturating_add(operations_len)
                .saturating_add(effects.len())
                .saturating_add(ssa.blocks().len()),
        )
        .unwrap_or(u64::MAX),
        None,
    )?;

    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(code_instructions.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(
                u64::try_from(log2_upper_bound(code_instructions.len()).saturating_add(1))
                    .unwrap_or(u64::MAX),
            )
            .saturating_mul(3),
        None,
    )?;

    // Match the whole physical method by unique BCI. CFG block order is not a source order, and
    // Phi nodes are allowed as control-flow evidence; neither may be flattened into a guessed
    // straight line. Duplicate, missing or extra members remain a refusal.
    let mut instructions_by_bci = std::collections::BTreeMap::new();
    let mut block_by_bci = std::collections::BTreeMap::new();
    for block in ssa.blocks() {
        crate::stop::poll(budget, None)?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            None,
        )?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(block.instructions().len())
                .unwrap_or(u64::MAX)
                .saturating_mul(2),
            None,
        )?;
        for instruction in block.instructions() {
            if instructions_by_bci
                .insert(instruction.bci(), instruction)
                .is_some()
                || block_by_bci
                    .insert(instruction.bci(), block.block())
                    .is_some()
            {
                return Ok(None);
            }
        }
    }
    let mut effects_by_bci = std::collections::BTreeMap::new();
    for effect in effects {
        crate::stop::poll(budget, Some(effect.bci()))?;
        if effects_by_bci.insert(effect.bci(), effect).is_some() {
            return Ok(None);
        }
    }
    if instructions_by_bci.len() != code_instructions.len()
        || effects_by_bci.len() != code_instructions.len()
    {
        return Ok(None);
    }

    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(code_instructions.len()).unwrap_or(u64::MAX),
        None,
    )?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(
            instructions_by_bci
                .len()
                .saturating_add(effects_by_bci.len()),
        )
        .unwrap_or(u64::MAX),
        None,
    )?;
    let mut local_reads = std::collections::BTreeSet::new();
    let mut parameter_writes = std::collections::BTreeSet::new();
    let mut parameter_read_bcis = Vec::new();
    let mut parameter_receiver_calls = Vec::new();
    for (raw, operands) in code_instructions.iter().zip(code_operands) {
        let Some(instruction) = instructions_by_bci.get(&raw.bci).copied() else {
            return Ok(None);
        };
        let Some(effect) = effects_by_bci.get(&raw.bci).copied() else {
            return Ok(None);
        };
        if operations.get(raw.bci).is_none() {
            return Ok(None);
        }
        let Some(block) = block_by_bci.get(&raw.bci).copied() else {
            return Ok(None);
        };
        crate::stop::poll(budget, Some(raw.bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            u64::try_from(
                instruction
                    .reads()
                    .len()
                    .saturating_add(instruction.writes().len())
                    .saturating_add(effect.locals_read().len())
                    .saturating_add(effect.locals_written().len())
                    .saturating_add(effect.handlers().len()),
            )
            .unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        let raw_opcode_matches = if raw.opcode == 0xc4 {
            operands.local.is_some_and(|local| local.wide)
        } else {
            raw.opcode == operands.effective_opcode
                && operands.local.is_none_or(|local| !local.wide)
        };
        let local_index = operands.local.map(|local| local.index);
        let short_local = match operands.effective_opcode {
            0x1a..=0x1d => Some(u16::from(operands.effective_opcode - 0x1a)),
            0x1e..=0x21 => Some(u16::from(operands.effective_opcode - 0x1e)),
            0x22..=0x25 => Some(u16::from(operands.effective_opcode - 0x22)),
            0x26..=0x29 => Some(u16::from(operands.effective_opcode - 0x26)),
            0x2a..=0x2d => Some(u16::from(operands.effective_opcode - 0x2a)),
            0x3b..=0x3e => Some(u16::from(operands.effective_opcode - 0x3b)),
            0x3f..=0x42 => Some(u16::from(operands.effective_opcode - 0x3f)),
            0x43..=0x46 => Some(u16::from(operands.effective_opcode - 0x43)),
            0x47..=0x4a => Some(u16::from(operands.effective_opcode - 0x47)),
            0x4b..=0x4e => Some(u16::from(operands.effective_opcode - 0x4b)),
            _ => None,
        };
        let local_access = match operands.effective_opcode {
            0x15..=0x19 | 0xa9 => local_index.map(|slot| (vec![slot], Vec::new())),
            0x1a..=0x2d => local_index
                .zip(short_local)
                .and_then(|(slot, expected)| (slot == expected).then(|| (vec![slot], Vec::new()))),
            0x36..=0x3a => local_index.map(|slot| (Vec::new(), vec![slot])),
            0x3b..=0x4e => local_index
                .zip(short_local)
                .and_then(|(slot, expected)| (slot == expected).then(|| (Vec::new(), vec![slot]))),
            0x84 => local_index.map(|slot| (vec![slot], vec![slot])),
            _ if operands.local.is_none() => Some((Vec::new(), Vec::new())),
            _ => None,
        };
        let Some((expected_local_reads, expected_local_writes)) = local_access else {
            return Ok(None);
        };
        if raw.bci != instruction.bci()
            || raw.bci != effect.bci()
            || effect.block() != block
            || !raw_opcode_matches
            || operands.effective_opcode != instruction.opcode()
            || operands.effective_opcode != effect.opcode()
        {
            return Ok(None);
        }
        let inside_certified_range =
            try_scope.is_some_and(|scope| raw.bci >= scope.start_bci && raw.bci < scope.end_bci);
        let expected_handlers: &[u32] = if inside_certified_range && effect.may_throw() {
            try_scope.map_or(&[], |scope| std::slice::from_ref(&scope.ordinal))
        } else {
            &[]
        };
        if effect.handlers() != expected_handlers {
            return Ok(None);
        }

        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(instruction.reads().len()).unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        let mut ssa_read_slots = instruction
            .reads()
            .iter()
            .filter_map(|(slot, _)| match slot {
                Slot::Local(index) => Some(*index),
                Slot::Stack(_) => None,
            })
            .collect::<Vec<_>>();
        ssa_read_slots.sort_unstable();
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(effect.locals_read().len()).unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        let mut effect_read_slots = effect.locals_read().to_vec();
        effect_read_slots.sort_unstable();
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(instruction.writes().len()).unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        let mut ssa_write_slots = instruction
            .writes()
            .iter()
            .filter_map(|(slot, _)| match slot {
                Slot::Local(index) => Some(*index),
                Slot::Stack(_) => None,
            })
            .collect::<Vec<_>>();
        ssa_write_slots.sort_unstable();
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(effect.locals_written().len()).unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        let mut effect_write_slots = effect.locals_written().to_vec();
        effect_write_slots.sort_unstable();
        let mut expected_local_reads = expected_local_reads;
        let mut expected_local_writes = expected_local_writes;
        expected_local_reads.sort_unstable();
        expected_local_writes.sort_unstable();
        if ssa_read_slots != effect_read_slots
            || ssa_write_slots != effect_write_slots
            || ssa_read_slots != expected_local_reads
            || ssa_write_slots != expected_local_writes
        {
            return Ok(None);
        }
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(ssa_read_slots.len()).unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        local_reads.extend(ssa_read_slots.iter().copied());
        for slot in instruction
            .reads()
            .iter()
            .filter_map(|(slot, _)| match slot {
                Slot::Local(index) if parameter_slots.contains(index) => Some(*index),
                _ => None,
            })
        {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(raw.bci),
            )?;
            parameter_read_bcis.push((slot, raw.bci));
        }
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(ssa_write_slots.len()).unwrap_or(u64::MAX),
            Some(raw.bci),
        )?;
        parameter_writes.extend(
            ssa_write_slots
                .iter()
                .filter(|slot| parameter_slots.contains(slot))
                .copied(),
        );

        // A List parameter is eligible for later source proof only when each direct formal load
        // has one physical invoke consumer as receiver. This records no element type; class-source
        // must still join the call target, local declaration and retained AST site.
        if matches!(instruction.opcode(), 0x19 | 0x2a..=0x2d) {
            let [(Slot::Local(slot), parameter_value)] = instruction.reads() else {
                continue;
            };
            if !parameter_slots.contains(slot) {
                continue;
            }
            let [(Slot::Stack(_), loaded_value)] = instruction.writes() else {
                continue;
            };
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                u64::try_from(ssa.value(*loaded_value).uses().len()).unwrap_or(u64::MAX),
                Some(raw.bci),
            )?;
            if !matches!(ssa.value(*parameter_value).def(), Definition::Entry { slot: Slot::Local(entry_slot), .. } if entry_slot == slot)
                || !matches!(ssa.value(*loaded_value).def(), Definition::Instruction { bci, .. } if *bci == raw.bci)
                || ssa.value(*loaded_value).uses().len() != 1
            {
                continue;
            }
            let use_bci = ssa.value(*loaded_value).uses()[0].bci();
            let Some(call_bci) = use_bci else {
                continue;
            };
            let Some(Operation::Invoke(target)) = operations.get(call_bci) else {
                continue;
            };
            let Some(call_instruction) = instructions_by_bci.get(&call_bci).copied() else {
                continue;
            };
            let Some(receiver) = generic_void_invoke_receiver_value(
                call_instruction.opcode(),
                target,
                call_instruction.reads(),
                budget,
                call_bci,
            )?
            else {
                continue;
            };
            if receiver == *loaded_value {
                parameter_receiver_calls.push(GenericVoidParameterReceiverCall {
                    parameter_slot: *slot,
                    load_bci: raw.bci,
                    call_bci,
                });
            }
        }
    }
    if !parameter_writes.is_empty() {
        return Ok(None);
    }

    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(parameter_slots.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let mut unread = Vec::with_capacity(parameter_slots.len());
    for slot in parameter_slots {
        crate::stop::poll(budget, None)?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            None,
        )?;
        if !local_reads.contains(slot) {
            unread.push(*slot);
        }
    }
    Ok(Some((
        unread,
        parameter_read_bcis,
        parameter_receiver_calls,
    )))
}

#[derive(Clone, Copy)]
struct GenericReturnProgramContext<'a> {
    program: &'a build::Program,
    names: &'a NameTable,
    ssa: &'a SsaTable,
    operations: &'a Operations,
    sites: &'a init::Sites,
}

fn generic_return_candidate(
    ctx: GenericReturnProgramContext<'_>,
    request: &RecoveryRequest<'_>,
    try_scope: Option<&crate::region::OrdinaryTryListScope>,
    budget: &mut Budget,
) -> Result<Option<GenericReturnCandidate>, StopReason> {
    let GenericReturnProgramContext {
        program,
        names,
        ssa,
        operations,
        sites,
    } = ctx;
    let Some(code) = request.ir.code() else {
        return Ok(None);
    };
    let parameter_types = request.facts.method().parameter_types();
    crate::stop::poll(budget, None)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(program.stmts.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1),
        None,
    )?;
    if program.ragged || program.stmts.is_empty() {
        return Ok(None);
    }
    if matches!(program.stmts[0].kind, StmtKind::Return { value: None }) {
        if program.statements != 1
            || code.stopped_at.is_some()
            || code.exception_handler_count != 0
            || !code.exception_handlers.is_empty()
            || code.instructions.len() != 1
            || code.instructions[0].opcode != 0xb1
            || ssa.blocks().len() != 1
            || !ssa.phis().is_empty()
            || ssa.blocks()[0].instructions().len() != 1
        {
            return Ok(None);
        }
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            2,
            Some(code.instructions[0].bci),
        )?;
        crate::stop::poll(budget, Some(code.instructions[0].bci))?;
        let instruction = &ssa.blocks()[0].instructions()[0];
        let mut body_operations = operations.iter();
        let Some((operation_bci, Operation::Return)) = body_operations.next() else {
            return Ok(None);
        };
        let effects = ssa.effects().instructions();
        if body_operations.next().is_some()
            || *operation_bci != instruction.bci()
            || instruction.bci() != code.instructions[0].bci
            || instruction.opcode() != 0xb1
            || !instruction.reads().is_empty()
            || !instruction.writes().is_empty()
            || program.stmts[0].origin.primary().bci() != instruction.bci()
            || !matches!(effects, [effect]
                if effect.bci() == instruction.bci()
                    && effect.opcode() == 0xb1
                    && effect.locals_read().is_empty()
                    && effect.locals_written().is_empty()
                    && !effect.may_throw()
                    && effect.handlers().is_empty())
        {
            return Ok(None);
        }
        let mut parameters = Vec::with_capacity(parameter_types.len());
        for slot in parameter_types.keys() {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                None,
            )?;
            let Some(name) = names.whole(*slot) else {
                return Ok(None);
            };
            parameters.push((*slot, name.text().to_owned()));
        }
        return Ok(Some(GenericReturnCandidate {
            parameters,
            value: GenericReturnValue::EmptyVoid,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
        }));
    }
    // This candidate records a complete structured void or primitive body and unchanged parameter
    // locals. It reuses the existing whole-Code census; the physical descriptor and actual return
    // opcode determine the result category.
    let descriptor_bytes = request.facts.method().raw_descriptor().0.as_slice();
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(descriptor_bytes.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let physical_result = request.facts.method().return_type();
    let expected_return_opcode = match physical_result.as_ref() {
        None => Some(0xb1),
        Some(Type::Boolean | Type::Byte | Type::Char | Type::Short | Type::Int) => Some(0xac),
        Some(Type::Long) => Some(0xad),
        Some(Type::Float) => Some(0xae),
        Some(Type::Double) => Some(0xaf),
        Some(Type::Reference(_)) => None,
    };
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(parameter_types.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let mut list_descriptor_formal = false;
    for ty in parameter_types.values() {
        crate::stop::poll(budget, None)?;
        if matches!(ty, Type::Reference(name) if name == "java.util.List") {
            list_descriptor_formal = true;
            break;
        }
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let mut return_opcodes_match = expected_return_opcode.is_some();
    for instruction in &code.instructions {
        crate::stop::poll(budget, Some(instruction.bci))?;
        if matches!(instruction.opcode, 0xac..=0xb1)
            && Some(instruction.opcode) != expected_return_opcode
        {
            return_opcodes_match = false;
        }
    }
    let return_shape_matches = program.stmts.last().is_some_and(|statement| {
        matches!(
            (&statement.kind, expected_return_opcode),
            (StmtKind::Return { value: None }, Some(0xb1))
                | (StmtKind::Return { value: Some(_), .. }, Some(0xac..=0xaf))
        )
    }) && return_opcodes_match
        && expected_return_opcode.is_some_and(|opcode| {
            code.instructions
                .last()
                .is_some_and(|instruction| instruction.opcode == opcode)
        });
    if return_shape_matches
        && (physical_result.is_none() || list_descriptor_formal)
        && !program.stmts.is_empty()
        && code.stopped_at.is_none()
        && (try_scope.is_some()
            || (code.exception_handler_count == 0 && code.exception_handlers.is_empty()))
        && !program.ragged
        && ssa.effects().instructions().len() == code.instructions.len()
    {
        crate::stop::poll(budget, None)?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(parameter_types.len()).unwrap_or(u64::MAX),
            None,
        )?;
        let parameter_slots: std::collections::BTreeSet<_> =
            parameter_types.keys().copied().collect();
        let census = if let Some(scope) = try_scope {
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                operations,
                &parameter_slots,
                Some(scope),
                budget,
            )?
        } else {
            generic_void_unread_parameter_slots(code, ssa, operations, &parameter_slots, budget)?
        };
        let Some((unread_parameter_slots, parameter_read_bcis, parameter_receiver_calls)) = census
        else {
            return Ok(None);
        };
        let mut parameters = Vec::with_capacity(parameter_types.len());
        for slot in parameter_types.keys() {
            crate::stop::poll(budget, None)?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                None,
            )?;
            let Some(name) = names.whole(*slot) else {
                return Ok(None);
            };
            parameters.push((*slot, name.text().to_owned()));
        }
        return Ok(Some(GenericReturnCandidate {
            parameters,
            value: GenericReturnValue::CompleteBody {
                result_type: physical_result.clone(),
                unread_parameter_slots,
                parameter_read_bcis,
                parameter_receiver_calls,
            },
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
        }));
    }
    let StmtKind::Return { value: Some(value) } = &program.stmts[0].kind else {
        return Ok(None);
    };
    if matches!(value.kind, ExprKind::NewArray { .. }) {
        return generic_array_creation_return_candidate(
            program, value, ssa, operations, request, budget,
        );
    }
    if let Some(target) = request.typed_functional_target {
        let instructions = code.instructions.as_slice();
        let bound = instructions.len() == 3;
        let site_index = usize::from(bound);
        let expected = if bound {
            &[0x2a, 0xba, 0xb0][..]
        } else {
            &[0xba, 0xb0][..]
        };
        let exact_code = code.stopped_at.is_none()
            && code.exception_handler_count == 0
            && code.exception_handlers.is_empty()
            && instructions
                .iter()
                .map(|instruction| instruction.opcode)
                .eq(expected.iter().copied())
            && instructions.get(site_index).is_some_and(|site| {
                site.bci == target.use_site && site.constant_pool_index == Some(target.site_cp)
            });
        let exact_program = program.statements == 1
            && program.stmts.len() == 1
            && !program.ragged
            && matches!(value.kind, ExprKind::MethodReference { .. })
            && value.origin.primary().bci() == target.use_site
            && value.origin.primary().cp() == Some(target.site_cp)
            && program.stmts[0].origin.primary().bci()
                == instructions.last().map_or(u32::MAX, |i| i.bci)
            && matches!(program.lambdas.as_slice(), [site]
                if site.use_site == target.use_site
                    && site.site_cp == target.site_cp
                    && site.typed_reference
                    && site.form == Some(crate::lambda::LambdaForm::MethodReference)
                    && site.refusal.is_none()
                    && match target.kind {
                        TypedFunctionalKind::FunctionStringInteger =>
                            site.sam_name.0.as_slice() == b"apply"
                                && site.evidence.sam_method_type.as_ref().map(|value| value.0.as_slice())
                                    == Some(b"(Ljava/lang/Object;)Ljava/lang/Object;".as_slice())
                                && site.evidence.instantiated_method_type.as_ref().map(|value| value.0.as_slice())
                                    == Some(b"(Ljava/lang/String;)Ljava/lang/Integer;".as_slice()),
                        TypedFunctionalKind::SupplierString =>
                            site.sam_name.0.as_slice() == b"get"
                                && site.evidence.sam_method_type.as_ref().map(|value| value.0.as_slice())
                                    == Some(b"()Ljava/lang/Object;".as_slice())
                                && site.evidence.instantiated_method_type.as_ref().map(|value| value.0.as_slice())
                                    == Some(b"()Ljava/lang/String;".as_slice()),
                    }
                    && site.captures.len() == usize::from(bound)
                    && (!bound || site.captures[0].bci == Some(0)));
        let exact_ssa = ssa.blocks().len() == 1
            && ssa.phis().is_empty()
            && ssa.blocks()[0].instructions().len() == instructions.len()
            && ssa.effects().instructions().len() == instructions.len()
            && ssa.blocks()[0]
                .instructions()
                .iter()
                .zip(instructions)
                .all(|(ssa, raw)| ssa.bci() == raw.bci && ssa.opcode() == raw.opcode);
        let exact_flow = if exact_ssa {
            let flow = ssa.blocks()[0].instructions();
            let site = &flow[site_index];
            let returned = &flow[site_index + 1];
            let capture = if bound {
                let load = &flow[0];
                matches!(load.reads(), [(Slot::Local(0), entry)]
                    if matches!(ssa.value(*entry).def(), Definition::Entry { slot: Slot::Local(0), .. }))
                    && matches!(load.writes(), [(Slot::Stack(_), written)]
                        if matches!(site.reads(), [(Slot::Stack(_), captured)] if captured == written))
            } else {
                site.reads().is_empty()
            };
            capture
                && matches!(site.writes(), [(Slot::Stack(_), produced)]
                    if matches!(returned.reads(), [(Slot::Stack(_), read)] if read == produced))
                && returned.writes().is_empty()
                && ssa
                    .effects()
                    .instructions()
                    .iter()
                    .zip(instructions)
                    .all(|(effect, raw)| {
                        effect.bci() == raw.bci
                            && effect.opcode() == raw.opcode
                            && effect.handlers().is_empty()
                    })
        } else {
            false
        };
        let exact_operations = operations.iter().collect::<Vec<_>>();
        let exact_operations = exact_operations.len() == instructions.len()
            && exact_operations.iter().zip(instructions).all(|((bci, operation), raw)| {
                **bci == raw.bci && match raw.opcode {
                    0x2a => matches!(operation, Operation::Load { slot: 0 }),
                    0xba => matches!(operation, Operation::InvokeDynamic(site) if site.cp() == target.site_cp),
                    0xb0 => matches!(operation, Operation::Return),
                    _ => false,
                }
            });
        if exact_code
            && exact_program
            && exact_ssa
            && exact_flow
            && exact_operations
            && parameter_types.is_empty()
        {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                u64::try_from(instructions.len()).unwrap_or(u64::MAX),
                Some(target.use_site),
            )?;
            crate::stop::poll(budget, Some(target.use_site))?;
            return Ok(Some(GenericReturnCandidate {
                parameters: Vec::new(),
                value: GenericReturnValue::TypedFunctional { target },
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
            }));
        }
        return Ok(None);
    }
    if matches!(value.kind, ExprKind::Null) {
        if program.statements != 1
            || !parameter_types.is_empty()
            || code.stopped_at.is_some()
            || code.exception_handler_count != 0
            || !code.exception_handlers.is_empty()
            || code.instructions.len() != 2
            || ssa.blocks().len() != 1
            || !ssa.phis().is_empty()
            || ssa.blocks()[0].instructions().len() != 2
        {
            return Ok(None);
        }
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            3,
            Some(code.instructions[0].bci),
        )?;
        let [push, returned] = &code.instructions[..] else {
            unreachable!("instruction count checked above")
        };
        let [ssa_push, ssa_return] = ssa.blocks()[0].instructions() else {
            unreachable!("SSA instruction count checked above")
        };
        let Some((Slot::Stack(pushed_slot), pushed_value)) = ssa_push.writes().first() else {
            return Ok(None);
        };
        let mut body_operations = operations.iter();
        let Some((push_operation_bci, Operation::Push(ConstantValue::Null))) =
            body_operations.next()
        else {
            return Ok(None);
        };
        let Some((return_operation_bci, Operation::Return)) = body_operations.next() else {
            return Ok(None);
        };
        let effects = ssa.effects().instructions();
        if body_operations.next().is_some()
            || push.opcode != 0x01
            || returned.opcode != 0xb0
            || push.bci.checked_add(1) != Some(returned.bci)
            || *push_operation_bci != push.bci
            || *return_operation_bci != returned.bci
            || ssa_push.bci() != push.bci
            || ssa_push.opcode() != push.opcode
            || !ssa_push.reads().is_empty()
            || !matches!(ssa_push.writes(), [(Slot::Stack(_), _)])
            || ssa_return.bci() != returned.bci
            || ssa_return.opcode() != returned.opcode
            || !matches!(ssa_return.reads(), [(Slot::Stack(slot), value)]
                if slot == pushed_slot && value == pushed_value)
            || !ssa_return.writes().is_empty()
            || value.origin.primary().provenance() != crate::source_map::Provenance::Direct
            || value.origin.primary().bci() != push.bci
            || program.stmts[0].origin.primary().provenance()
                != crate::source_map::Provenance::Direct
            || program.stmts[0].origin.primary().bci() != returned.bci
            || !matches!(effects, [push_effect, return_effect]
                if push_effect.bci() == push.bci
                    && push_effect.opcode() == push.opcode
                    && push_effect.locals_read().is_empty()
                    && push_effect.locals_written().is_empty()
                    && push_effect.stack_delta() == 1
                    && !push_effect.may_throw()
                    && push_effect.handlers().is_empty()
                    && return_effect.bci() == returned.bci
                    && return_effect.opcode() == returned.opcode
                    && return_effect.locals_read().is_empty()
                    && return_effect.locals_written().is_empty()
                    && return_effect.stack_delta() == -1
                    && !return_effect.may_throw()
                    && return_effect.handlers().is_empty())
        {
            return Ok(None);
        }
        crate::stop::poll(budget, Some(returned.bci))?;
        return Ok(Some(GenericReturnCandidate {
            parameters: Vec::new(),
            value: GenericReturnValue::NullLiteral,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
        }));
    }
    let mut parameters = Vec::new();
    for slot in parameter_types.keys() {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            None,
        )?;
        let Some(name) = names.whole(*slot) else {
            return Ok(None);
        };
        parameters.push((*slot, name.text().to_owned()));
    }
    let mut local_reads = std::collections::BTreeMap::new();
    let mut branch_bcis = std::collections::BTreeSet::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                1,
                Some(instruction.bci()),
            )?;
            crate::stop::poll(budget, Some(instruction.bci()))?;
            if instruction.writes().iter().any(|(slot, _)| matches!(slot, Slot::Local(index) if parameter_types.contains_key(index))) {
                return Ok(None);
            }
            if matches!(instruction.opcode(), 0x99..=0xa6 | 0xc6..=0xc7) {
                branch_bcis.insert(instruction.bci());
            }
            if matches!(instruction.opcode(), 0x15..=0x2d) {
                let mut reads = instruction
                    .reads()
                    .iter()
                    .filter_map(|(slot, _)| match slot {
                        Slot::Local(index) => Some(*index),
                        Slot::Stack(_) => None,
                    });
                if let Some(slot) = reads.next()
                    && reads.next().is_none()
                    && local_reads
                        .insert(instruction.bci(), slot)
                        .is_some_and(|old| old != slot)
                {
                    return Ok(None);
                }
            }
        }
    }
    let local = |expr: &Expr, allow_branch_anchor: bool| -> Option<u16> {
        let ExprKind::Local(name) = &expr.kind else {
            return None;
        };
        if (!allow_branch_anchor && !expr.origin.derived().is_empty())
            || expr.origin.primary().provenance() != crate::source_map::Provenance::Direct
            || (allow_branch_anchor
                && expr
                    .origin
                    .derived()
                    .iter()
                    .any(|anchor| !branch_bcis.contains(&anchor.bci())))
        {
            return None;
        }
        let (slot, _) = parameters
            .iter()
            .find(|(_, parameter_name)| parameter_name == name)?;
        let bci = expr.origin.primary().bci();
        if local_reads.get(&bci) != Some(slot) {
            return None;
        }
        Some(*slot)
    };
    let member_creation =
        || -> Option<(MemberInnerTargetInput, u16)> {
            if !branch_bcis.is_empty()
                || !code.exception_handlers.is_empty()
                || code.exception_handler_count != 0
                || ssa.blocks().len() != 1
                || !ssa.phis().is_empty()
                || code.stopped_at.is_some()
                || program.statements != 1
                || code.instructions.last().is_none_or(|instruction| {
                    instruction.opcode != 0xb0
                        || instruction.bci != program.stmts[0].origin.primary().bci()
                })
            {
                return None;
            }
            let ExprKind::New {
                qualifier: Some(qualifier),
                member_name: Some(member_name),
                diamond,
                ..
            } = &value.kind
            else {
                return None;
            };
            let qualifier_slot = local(qualifier, false)?;
            let qualifier_type = parameter_types.get(&qualifier_slot)?;
            let mut anchors = std::collections::BTreeSet::new();
            anchors.extend(program.stmts[0].origin.bcis());
            collect_expression_anchors(value, &mut anchors);
            // A source-level return candidate may only replace a complete same-run body. Every
            // physical instruction must have an AST anchor; a NOP is the only instruction whose
            // absence from Java text has no effect.
            if code.instructions.iter().any(|instruction| {
                instruction.opcode != 0x00 && !anchors.contains(&instruction.bci)
            }) {
                return None;
            }
            let site = value
                .origin
                .derived()
                .iter()
                .filter_map(|origin| sites.site_at_head(origin.bci()))
                .find(|site| {
                    site.constructor == value.origin.primary().bci()
                        && site.member_inner.as_ref().is_some_and(|member| {
                            member.qualifier == qualifier.origin.primary().bci()
                                && member.simple_name == *member_name
                                && member.generic_diamond == *diamond
                        })
                })?;
            let selected = request.member_inner_targets.iter().find(|target| {
                target.owner == site.class
                    && target.simple_name == *member_name
                    && site
                        .member_inner
                        .as_ref()
                        .is_some_and(|member| target.outer == member.outer)
                    && target.source_type_path.iter().any(|segment| {
                        segment.binary_name == target.outer
                            && crate::names::source_class_name(&segment.binary_name)
                                .is_some_and(|name| qualifier_type == &Type::Reference(name))
                    })
            })?;
            Some((selected.clone(), qualifier_slot))
        };
    let static_member_creation =
        || -> Option<(StaticMemberTargetInput, &crate::init::Site)> {
            if !branch_bcis.is_empty()
                || !code.exception_handlers.is_empty()
                || code.exception_handler_count != 0
                || ssa.blocks().len() != 1
                || !ssa.phis().is_empty()
                || code.stopped_at.is_some()
                || program.statements != 1
                || code.instructions.last().is_none_or(|instruction| {
                    instruction.opcode != 0xb0
                        || instruction.bci != program.stmts[0].origin.primary().bci()
                })
            {
                return None;
            }
            let ExprKind::New {
                ty,
                qualifier: None,
                member_name: None,
                args,
                ..
            } = &value.kind
            else {
                return None;
            };
            if !args.is_empty() {
                return None;
            }
            let mut anchors = std::collections::BTreeSet::new();
            anchors.extend(program.stmts[0].origin.bcis());
            collect_expression_anchors(value, &mut anchors);
            if code.instructions.iter().any(|instruction| {
                instruction.opcode != 0x00 && !anchors.contains(&instruction.bci)
            }) {
                return None;
            }
            let site = value
                .origin
                .derived()
                .iter()
                .filter_map(|origin| sites.site_at_head(origin.bci()))
                .find(|site| {
                    site.constructor == value.origin.primary().bci() && site.arguments.is_empty()
                })?;
            let target = request.static_member_target.filter(|target| {
                target.owner == site.class
                    && target.constructor_descriptor.0 == b"()V"
                    && target.source_type_path.last().is_some_and(|segment| {
                        segment.binary_name == site.class
                            && (crate::names::source_class_name(&segment.binary_name).as_deref()
                                == Some(ty.as_str())
                                || segment.source_name == *ty)
                    })
            })?;
            Some((target.clone(), site))
        };
    let value = match &value.kind {
        ExprKind::Local(_) => GenericReturnValue::Parameter(match local(value, false) {
            Some(slot) => slot,
            None => return Ok(None),
        }),
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            let (Some(test), Some(when_true), Some(when_false)) = (
                local(test, true),
                local(when_true, false),
                local(when_false, false),
            ) else {
                return Ok(None);
            };
            if parameter_types.get(&test) != Some(&Type::Boolean) {
                return Ok(None);
            }
            GenericReturnValue::Conditional {
                test,
                when_true,
                when_false,
            }
        }
        ExprKind::New { .. } => match member_creation() {
            Some((target, qualifier_slot)) => GenericReturnValue::MemberCreation {
                target: Box::new(target),
                qualifier_slot,
            },
            None => match static_member_creation() {
                Some((target, site)) => GenericReturnValue::StaticMemberCreation {
                    target: Box::new(target),
                    allocation_bci: site.head,
                    copy_bci: site.dup,
                    constructor_bci: site.constructor,
                },
                None => return Ok(None),
            },
        },
        _ => return Ok(None),
    };
    Ok(Some(GenericReturnCandidate {
        parameters,
        value,
        #[cfg(any(test, feature = "test-support"))]
        observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
    }))
}

/// Prove the exact single-return array creation handed to class-source Signature projection.
///
/// This is deliberately a candidate over the already committed AST: the builder's array plan has
/// proved the initializer and its stores, while this function proves that this complete physical
/// method returns that root allocation and that no physical instruction fell outside the AST.
fn generic_array_creation_return_candidate(
    program: &build::Program,
    expression: &Expr,
    ssa: &SsaTable,
    operations: &Operations,
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
) -> Result<Option<GenericReturnCandidate>, StopReason> {
    let Some(code) = request.ir.code() else {
        return Ok(None);
    };
    let parameter_types = request.facts.method().parameter_types();
    if !parameter_types.is_empty()
        || request.typed_functional_target.is_some()
        || program.ragged
        || program.statements != 1
        || program.stmts.len() != 1
        || code.stopped_at.is_some()
        || code.exception_handler_count != 0
        || !code.exception_handlers.is_empty()
        || ssa.blocks().len() != 1
        || !ssa.phis().is_empty()
        || ssa.blocks()[0].instructions().len() != code.instructions.len()
        || ssa.effects().instructions().len() != code.instructions.len()
    {
        return Ok(None);
    }
    let ExprKind::NewArray {
        element,
        lengths,
        initializers: Some(_),
        total_dimensions,
    } = &expression.kind
    else {
        return Ok(None);
    };
    if !lengths.is_empty() || *total_dimensions == 0 {
        return Ok(None);
    }
    let StmtKind::Return {
        value: Some(returned),
    } = &program.stmts[0].kind
    else {
        return Ok(None);
    };
    if !std::ptr::eq(returned, expression) {
        return Ok(None);
    }
    let Some(return_instruction) = code.instructions.last() else {
        return Ok(None);
    };
    let allocation_bci = expression.origin.primary().bci();
    let return_bci = return_instruction.bci;
    crate::stop::poll(budget, Some(allocation_bci))?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::from(*total_dimensions),
        Some(allocation_bci),
    )?;
    let array_type = format!(
        "{}{}",
        element.spell(),
        "[]".repeat(usize::from(*total_dimensions))
    );
    let actual_array_type = Type::Reference(array_type.clone());
    if expression.presented.as_ref() != Some(&actual_array_type)
        || request.facts.method().return_type().as_ref() != Some(&actual_array_type)
        || expression.origin.primary().provenance() != crate::source_map::Provenance::Direct
        || program.stmts[0].origin.primary().bci() != return_bci
        || program.stmts[0].origin.primary().provenance() != crate::source_map::Provenance::Direct
        || return_instruction.opcode != 0xb0
    {
        return Ok(None);
    }

    // An expression origin is only useful for a physical-closure claim if collecting it is
    // controlled by this same run's budget. Count nodes and anchors while walking; do not first
    // build an unmetered anchor tree and charge it afterward.
    let mut anchors = std::collections::BTreeSet::new();
    collect_array_return_anchors(
        &program.stmts[0].origin,
        expression,
        &mut anchors,
        budget,
        0,
    )?;

    let mut operations_iter = operations.iter();
    let mut allocation_instruction = None;
    let mut return_ssa = None;
    for ((ssa_instruction, effect), raw) in ssa.blocks()[0]
        .instructions()
        .iter()
        .zip(ssa.effects().instructions())
        .zip(&code.instructions)
    {
        crate::stop::poll(budget, Some(raw.bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(raw.bci),
        )?;
        let Some((operation_bci, operation)) = operations_iter.next() else {
            return Ok(None);
        };
        if *operation_bci != raw.bci
            || ssa_instruction.bci() != raw.bci
            || ssa_instruction.opcode() != raw.opcode
            || effect.bci() != raw.bci
            || effect.opcode() != raw.opcode
            || !effect.handlers().is_empty()
        {
            return Ok(None);
        }
        if raw.opcode != 0x00 && !anchors.contains(&raw.bci) {
            return Ok(None);
        }
        if raw.bci == allocation_bci {
            let Operation::NewArray {
                element: decoded_element,
                dimensions,
                total_dimensions: decoded_total_dimensions,
            } = operation
            else {
                return Ok(None);
            };
            if decoded_element != element
                || *dimensions != 1
                || decoded_total_dimensions != total_dimensions
            {
                return Ok(None);
            }
            allocation_instruction = Some(ssa_instruction);
        }
        if raw.bci == return_bci {
            if !matches!(operation, Operation::Return) {
                return Ok(None);
            }
            return_ssa = Some(ssa_instruction);
        } else if matches!(operation, Operation::Return) {
            return Ok(None);
        }
    }
    if operations_iter.next().is_some() {
        return Ok(None);
    }
    let (Some(allocation_instruction), Some(return_ssa)) = (allocation_instruction, return_ssa)
    else {
        return Ok(None);
    };
    if return_ssa.bci() != return_bci
        || return_ssa.opcode() != 0xb0
        || !return_ssa.writes().is_empty()
        || !matches!(return_ssa.reads(), [(Slot::Stack(_), _)])
    {
        return Ok(None);
    }
    let [(Slot::Stack(_), returned_value)] = return_ssa.reads() else {
        return Ok(None);
    };
    if !ssa_value_flows_from_array_allocation(
        ssa,
        *returned_value,
        return_bci,
        allocation_bci,
        allocation_instruction,
        budget,
    )? {
        return Ok(None);
    }
    crate::stop::poll(budget, Some(return_bci))?;
    Ok(Some(GenericReturnCandidate {
        parameters: Vec::new(),
        value: GenericReturnValue::ArrayCreation {
            array_type,
            allocation_bci,
            return_bci,
        },
        #[cfg(any(test, feature = "test-support"))]
        observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
    }))
}

/// Meter the complete expression tree while retaining every origin used by the physical closure.
fn collect_array_return_anchors(
    statement_origin: &OriginSet,
    expression: &Expr,
    anchors: &mut std::collections::BTreeSet<u32>,
    budget: &mut Budget,
    depth: usize,
) -> Result<(), StopReason> {
    fn add_origins(
        origin: &OriginSet,
        anchors: &mut std::collections::BTreeSet<u32>,
        budget: &mut Budget,
    ) -> Result<(), StopReason> {
        for anchor in std::iter::once(origin.primary()).chain(origin.derived()) {
            crate::stop::poll(budget, Some(anchor.bci()))?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(anchor.bci()),
            )?;
            anchors.insert(anchor.bci());
        }
        Ok(())
    }
    fn visit(
        expression: &Expr,
        anchors: &mut std::collections::BTreeSet<u32>,
        budget: &mut Budget,
        depth: usize,
    ) -> Result<(), StopReason> {
        use ExprKind::*;
        let at = expression.origin.primary().bci();
        if depth > build::MAX_VALUE_DEPTH {
            return Err(StopReason::Interrupted {
                code: crate::stop::RECURSION_BOUND_CODE,
                at: Some(at),
            });
        }
        crate::stop::poll(budget, Some(at))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(at),
        )?;
        add_origins(&expression.origin, anchors, budget)?;
        macro_rules! child {
            ($value:expr) => {
                visit($value, anchors, budget, depth + 1)?
            };
        }
        match &expression.kind {
            ArrayAssign { target, value, .. } => {
                child!(target);
                child!(value);
            }
            LocalAssign { value, .. }
            | InstanceOf { value, .. }
            | Field {
                receiver: value, ..
            }
            | PostfixUpdate { target: value, .. }
            | PrefixUpdate { target: value, .. }
            | ArrayLength { array: value }
            | Cast { value, .. }
            | Not { value }
            | Neg { value } => child!(value),
            Call { receiver, args, .. } => {
                if let Some(receiver) = receiver {
                    child!(receiver);
                }
                for argument in args {
                    child!(argument);
                }
            }
            New {
                qualifier, args, ..
            } => {
                if let Some(qualifier) = qualifier {
                    child!(qualifier);
                }
                for argument in args {
                    child!(argument);
                }
            }
            Lambda {
                body: crate::ast::LambdaBody::Expression(body),
                ..
            } => child!(body),
            // The block's statements are inside the closure too; their expressions are metered
            // one depth past the lambda, with the statements' own origins.
            Lambda {
                body: crate::ast::LambdaBody::Block(stmts),
                ..
            } => for_each_statement_parts(stmts, &mut |part| match part {
                StatementPart::Statement(stmt) => add_origins(&stmt.origin, anchors, budget),
                StatementPart::Expression(expression) => {
                    visit(expression, anchors, budget, depth + 1)
                }
            })?,
            MethodReference { qualifier, .. } => child!(qualifier),
            Index { array, index }
            | Binary {
                left: array,
                right: index,
                ..
            } => {
                child!(array);
                child!(index);
            }
            NewArray {
                lengths,
                initializers,
                ..
            } => {
                for length in lengths {
                    child!(length);
                }
                if let Some(initializers) = initializers {
                    for initializer in initializers {
                        child!(initializer);
                    }
                }
            }
            Conditional {
                test,
                when_true,
                when_false,
            } => {
                child!(test);
                child!(when_true);
                child!(when_false);
            }
            IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                child!(selector);
                for arm in arms {
                    child!(&arm.value);
                }
                child!(default);
            }
            TypeSwitch {
                selector,
                arms,
                default,
            } => {
                child!(selector);
                for expression in arms.iter().flat_map(|arm| arm.expressions()) {
                    child!(expression);
                }
                if let Some(default) = default {
                    child!(default);
                }
            }
            Concat { parts } => {
                for part in parts {
                    child!(&part.value);
                }
            }
            Local(_)
            | Integer(_)
            | IntegerConstantName { .. }
            | Boolean(_)
            | Long(_)
            | Float(_)
            | Double(_)
            | Str(_)
            | Null
            | ClassLiteral { .. }
            | Path(_)
            | QualifiedThis { .. }
            | Super { .. } => {}
        }
        Ok(())
    }

    add_origins(statement_origin, anchors, budget)?;
    visit(expression, anchors, budget, depth)
}

/// Follow only SSA values copied by `dup` from the areturn input to this root allocation.
fn ssa_value_flows_from_array_allocation(
    ssa: &SsaTable,
    mut value: jarde_jvm::method_ir::ValueId,
    return_bci: u32,
    allocation_bci: u32,
    allocation_instruction: &jarde_jvm::method_ir::SsaInstruction,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let mut consumer_bci = return_bci;
    let mut later_bci = return_bci;
    let mut instructions = ssa.blocks()[0].instructions().iter().rev();
    loop {
        crate::stop::poll(budget, Some(consumer_bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(consumer_bci),
        )?;
        let current = ssa.value(value);
        if current.uses().len() != 1 || current.uses()[0].bci() != Some(consumer_bci) {
            return Ok(false);
        }
        let Definition::Instruction { bci, .. } = current.def() else {
            return Ok(false);
        };
        if *bci == allocation_bci {
            return Ok(allocation_instruction.bci() == allocation_bci
                && matches!(allocation_instruction.writes(), [(Slot::Stack(_), written)] if written == &value));
        }
        if *bci >= later_bci {
            return Ok(false);
        }
        let instruction = loop {
            let Some(instruction) = instructions.next() else {
                return Ok(false);
            };
            crate::stop::poll(budget, Some(instruction.bci()))?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(instruction.bci()),
            )?;
            if instruction.bci() == *bci {
                break instruction;
            }
            if instruction.bci() < *bci {
                return Ok(false);
            }
        };
        if instruction.opcode() != 0x59
            || !matches!(instruction.reads(), [(Slot::Stack(_), _)])
            || instruction.writes().len() != 2
            || instruction
                .writes()
                .iter()
                .any(|(slot, _)| !matches!(slot, Slot::Stack(_)))
            || !instruction
                .writes()
                .iter()
                .any(|(slot, written)| matches!(slot, Slot::Stack(_)) && *written == value)
        {
            return Ok(false);
        }
        let [(Slot::Stack(_), source)] = instruction.reads() else {
            return Ok(false);
        };
        if ssa.value(*source).ty() != current.ty() {
            return Ok(false);
        }
        later_bci = *bci;
        consumer_bci = *bci;
        value = *source;
    }
}

/// Attach switch evidence to the expression that reached the committed return statement.
fn type_switch_obligation(program: &build::Program) -> Option<ProofObligationDraft> {
    let [statement] = program.stmts.as_slice() else {
        return None;
    };
    let StmtKind::Return { value: Some(value) } = &statement.kind else {
        return None;
    };
    let ExprKind::TypeSwitch { arms, default, .. } = &value.kind else {
        return None;
    };

    use crate::ast::TypeSwitchLabel;
    let has_record = arms
        .iter()
        .any(|arm| matches!(&arm.label, TypeSwitchLabel::Record { .. }));
    let has_guard = arms.iter().any(|arm| arm.label.guard().is_some());
    let note = if has_record && default.is_none() {
        "verified exhaustive Java 21 record-pattern switch expression over sealed selector"
    } else if has_record && has_guard {
        "verified guarded Java 21 record-pattern switch expression with MatchException semantics"
    } else if has_record {
        "verified Java 21 record-pattern switch expression with MatchException semantics"
    } else if has_guard {
        "verified guarded Java 21 type-switch expression with monotonic restart and independent default"
    } else if arms
        .iter()
        .any(|arm| matches!(arm.label, TypeSwitchLabel::Null))
    {
        "verified Java 21 explicit null arm, type arms and independent default"
    } else if default.is_none() {
        "verified exhaustive Java 21 type-switch expression over sealed selector"
    } else if arms.len() == 1 {
        "verified single Java 21 type arm and independent default"
    } else {
        "verified Java 21 type-switch arms and independent default"
    };
    let mut positions = statement.origin.bcis();
    collect_expression_anchors(value, &mut positions);
    Some(ProofObligationDraft::proved(
        crate::pass::SWITCH.rule(),
        Some(value.origin.primary().bci()),
        positions.into_iter().collect(),
        note,
    ))
}

/// Retain every bytecode origin represented by one complete return expression. The member-return
/// candidate compares this set with the method's instruction table before it can affect a header.
pub(crate) fn collect_expression_anchors(
    expr: &Expr,
    anchors: &mut std::collections::BTreeSet<u32>,
) {
    anchors.extend(expr.origin.bcis());
    match &expr.kind {
        ExprKind::LocalAssign { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Field {
            receiver: value, ..
        }
        | ExprKind::PostfixUpdate { target: value, .. }
        | ExprKind::PrefixUpdate { target: value, .. }
        | ExprKind::ArrayLength { array: value }
        | ExprKind::Cast { value, .. }
        | ExprKind::Not { value }
        | ExprKind::Neg { value } => collect_expression_anchors(value, anchors),
        ExprKind::ArrayAssign { target, value, .. } => {
            collect_expression_anchors(target, anchors);
            collect_expression_anchors(value, anchors);
        }
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                collect_expression_anchors(receiver, anchors);
            }
            for arg in args {
                collect_expression_anchors(arg, anchors);
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                collect_expression_anchors(qualifier, anchors);
            }
            for arg in args {
                collect_expression_anchors(arg, anchors);
            }
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Expression(body),
            ..
        } => collect_expression_anchors(body, anchors),
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Block(stmts),
            ..
        } => for_each_statement_parts(stmts, &mut |part| match part {
            StatementPart::Statement(stmt) => {
                anchors.extend(stmt.origin.bcis());
                Ok(())
            }
            StatementPart::Expression(expression) => {
                collect_expression_anchors(expression, anchors);
                Ok(())
            }
        })
        .unwrap_or_else(|stop| unreachable!("{stop:?}")),
        ExprKind::MethodReference { qualifier, .. } => {
            collect_expression_anchors(qualifier, anchors)
        }
        ExprKind::Index { array, index }
        | ExprKind::Binary {
            left: array,
            right: index,
            ..
        } => {
            collect_expression_anchors(array, anchors);
            collect_expression_anchors(index, anchors);
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for value in lengths {
                collect_expression_anchors(value, anchors);
            }
            if let Some(values) = initializers {
                for value in values {
                    collect_expression_anchors(value, anchors);
                }
            }
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            collect_expression_anchors(test, anchors);
            collect_expression_anchors(when_true, anchors);
            collect_expression_anchors(when_false, anchors);
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            collect_expression_anchors(selector, anchors);
            for arm in arms {
                collect_expression_anchors(&arm.value, anchors);
            }
            collect_expression_anchors(default, anchors);
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            collect_expression_anchors(selector, anchors);
            for expression in arms.iter().flat_map(|arm| arm.expressions()) {
                collect_expression_anchors(expression, anchors);
            }
            if let Some(default) = default {
                collect_expression_anchors(default, anchors);
            }
        }
        ExprKind::Concat { parts } => {
            for part in parts {
                collect_expression_anchors(&part.value, anchors);
            }
        }
        ExprKind::Local(_)
        | ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
    }
}

#[derive(Clone, Copy)]
struct GenericConstructorCandidateInput<'a> {
    program: &'a build::Program,
    names: &'a NameTable,
    ssa: &'a SsaTable,
    operations: &'a Operations,
    code: &'a jarde_reader::classfile::MethodCodeFacts,
    prologues: &'a init::Prologues,
    parameter_types: &'a std::collections::BTreeMap<u16, Type>,
    constructor_descriptor: &'a [u8],
    declaring_class: Option<&'a [u8]>,
}

/// Capture a complete constructor shape proved from its AST, Code, SSA, operations, and effects:
/// an empty Object() body, ordered forwarding to the selected superclass constructor, or direct
/// parameter-to-field writes after Object(). The prologue is the decision from which the selected
/// `InitRecord` is materialized; carrying it makes this sidecar independent of evidence selection.
fn generic_constructor_candidate(
    input: GenericConstructorCandidateInput<'_>,
    budget: &mut Budget,
) -> Result<Option<GenericConstructorCandidate>, StopReason> {
    let GenericConstructorCandidateInput {
        program,
        names,
        ssa,
        operations,
        code,
        prologues,
        parameter_types,
        constructor_descriptor,
        declaring_class: _,
    } = input;
    macro_rules! no_candidate {
        ($stage:expr) => {{ return Ok(None) }};
    }
    crate::stop::poll(budget, None)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        u64::try_from(program.stmts.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1),
        None,
    )?;
    if program.ragged
        || program.stmts.len() < 2
        || program.statements != program.stmts.len()
        || code.stopped_at.is_some()
        || code.exception_handler_count != 0
        || !code.exception_handlers.is_empty()
        || ssa.blocks().len() != 1
        || !ssa.phis().is_empty()
    {
        no_candidate!("shape");
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        9,
        None,
    )?;
    if program.stmts.len() > 2
        || (code.instructions.len() != 3 && code.instructions.len() != parameter_types.len() + 3)
    {
        return generic_constructor_field_writes_candidate(input, budget);
    }
    let parameter_slots: Vec<u16> = parameter_types.keys().copied().collect();
    let StmtKind::ConstructorCall {
        target: ConstructorTarget::Super,
        args,
    } = &program.stmts[0].kind
    else {
        no_candidate!("ast");
    };
    let unused_parameters = !parameter_slots.is_empty() && args.is_empty();
    if (args.len() != parameter_slots.len() && !unused_parameters)
        || !matches!(program.stmts[1].kind, StmtKind::Return { value: None })
    {
        no_candidate!("init");
    }

    let init = prologues.record();
    let Some(init_bci) = init.bci else {
        no_candidate!("target");
    };
    if !init.presented
        || init.target != Some(ConstructorTarget::Super)
        || init.class.is_none()
        || init.declared.is_none()
        || init_bci != program.stmts[0].origin.primary().bci()
    {
        no_candidate!("instructions");
    }
    let Some(Operation::Invoke(target)) = operations.get(init_bci) else {
        no_candidate!("effects");
    };
    if target.kind() != crate::facts::InvokeKind::Special
        || Some(target.owner()) != init.class.as_deref()
        || target.name() != "<init>"
        || if unused_parameters {
            target.owner() != "java/lang/Object" || target.descriptor() != "()V"
        } else {
            target.raw_descriptor().0 != constructor_descriptor
        }
        || !constructor_descriptor.ends_with(b")V")
        || target.is_interface_reference()
    {
        no_candidate!("ssa-receiver");
    }

    let mut expected_opcodes = Vec::with_capacity(parameter_slots.len() + 3);
    expected_opcodes.push(0x2a);
    let forwarded_parameter_slots = if unused_parameters {
        &[][..]
    } else {
        parameter_slots.as_slice()
    };
    expected_opcodes.extend(forwarded_parameter_slots.iter().map(|slot| {
        let Some(ty) = parameter_types.get(slot) else {
            return 0;
        };
        let (compact, generic) = match ty {
            Type::Long => (0x1e, 0x16),
            Type::Float => (0x22, 0x17),
            Type::Double => (0x26, 0x18),
            Type::Reference(_) => (0x2a, 0x19),
            Type::Int | Type::Boolean | Type::Byte | Type::Char | Type::Short => (0x1a, 0x15),
        };
        if *slot <= 3 {
            compact + u8::try_from(*slot).unwrap_or(0)
        } else {
            generic
        }
    }));
    expected_opcodes.extend([0xb7, 0xb1]);
    let block = &ssa.blocks()[0];
    if block.instructions().len() != expected_opcodes.len()
        || block
            .instructions()
            .iter()
            .zip(expected_opcodes.iter().copied())
            .any(|(instruction, expected)| instruction.opcode() != expected)
        || code
            .instructions
            .iter()
            .zip(expected_opcodes.iter().copied())
            .any(|(instruction, expected)| instruction.opcode != expected)
        || operations.iter().count() != expected_opcodes.len()
    {
        no_candidate!("opcode-shape");
    }
    let effects = ssa.effects().instructions();
    if effects.len() != expected_opcodes.len()
        || effects
            .iter()
            .zip(
                expected_opcodes
                    .iter()
                    .copied()
                    .map(|opcode| (opcode, opcode == 0xb7)),
            )
            .any(|(effect, (expected, may_throw))| {
                effect.opcode() != expected
                    || !effect.handlers().is_empty()
                    || effect.may_throw() != may_throw
            })
    {
        no_candidate!("effects");
    }
    let instructions = block.instructions();
    let [(Slot::Stack(0), receiver)] = instructions[0].writes() else {
        return Ok(None);
    };
    if !matches!(instructions[0].reads(), [(Slot::Local(0), _)])
        || !instructions.last().is_some_and(|instruction| {
            instruction.reads().is_empty() && instruction.writes().is_empty()
        })
    {
        no_candidate!("receiver");
    }

    let mut forwarded_values = Vec::with_capacity(forwarded_parameter_slots.len());
    for (index, slot) in forwarded_parameter_slots.iter().enumerate() {
        let Some(instruction) = instructions.get(index + 1) else {
            no_candidate!("forwarding");
        };
        if !matches!(operations.get(code.instructions[index + 1].bci), Some(Operation::Load { slot: loaded }) if loaded == slot)
            || !matches!(instruction.reads(), [(Slot::Local(local), _)] if local == slot)
            || !matches!(args.get(index).map(|arg| &arg.kind), Some(crate::ast::ExprKind::Local(name)) if names.whole(*slot).is_some_and(|expected| expected.text() == name))
        {
            no_candidate!("forwarding");
        }
        let [(Slot::Stack(_), value)] = instruction.writes() else {
            no_candidate!("forwarding-output");
        };
        forwarded_values.push(*value);
    }
    let invoke_index = forwarded_parameter_slots.len() + 1;
    let Some(invoke_instruction) = code.instructions.get(invoke_index) else {
        no_candidate!("invoke-ssa");
    };
    let invoke_reads = instructions[invoke_index].reads();
    let expected_invocation_values = forwarded_values
        .iter()
        .rev()
        .copied()
        .chain(std::iter::once(*receiver));
    if !matches!(operations.get(invoke_instruction.bci), Some(Operation::Invoke(actual)) if actual == target)
        || invoke_reads.len() != forwarded_values.len() + 1
        || invoke_reads
            .iter()
            .map(|(_, value)| *value)
            .ne(expected_invocation_values)
        || !matches!(invoke_reads.last(), Some((Slot::Stack(0), value)) if *value == *receiver)
        || instructions[invoke_index].writes().len() != 1
        || !matches!(instructions[invoke_index].writes()[0].0, Slot::Local(0))
    {
        no_candidate!("invoke");
    }

    let mut parameters = Vec::with_capacity(parameter_types.len());
    for slot in &parameter_slots {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            None,
        )?;
        let Some(name) = names.whole(*slot) else {
            no_candidate!("parameter-name");
        };
        parameters.push((*slot, name.text().to_owned()));
    }
    Ok(Some(GenericConstructorCandidate {
        parameters,
        forwarded_parameter_slots: forwarded_parameter_slots.to_vec(),
        field_writes: Vec::new(),
        init,
        #[cfg(any(test, feature = "test-support"))]
        observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
    }))
}

/// Prove the deliberately small constructor initializer: Object(), followed by one or more direct
/// writes of unchanged parameter loads to this class's instance fields, then return.
fn generic_constructor_field_writes_candidate(
    input: GenericConstructorCandidateInput<'_>,
    budget: &mut Budget,
) -> Result<Option<GenericConstructorCandidate>, StopReason> {
    let GenericConstructorCandidateInput {
        program,
        names,
        ssa,
        operations,
        code,
        prologues,
        parameter_types,
        constructor_descriptor,
        declaring_class,
    } = input;
    macro_rules! no_candidate {
        () => {{ return Ok(None) }};
    }
    crate::stop::poll(budget, None)?;
    let field_count = program.stmts.len().saturating_sub(2);
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        u64::try_from(field_count)
            .unwrap_or(u64::MAX)
            .saturating_mul(7)
            .saturating_add(
                u64::try_from(parameter_types.len())
                    .unwrap_or(u64::MAX)
                    .saturating_mul(2),
            ),
        None,
    )?;
    if field_count == 0
        || program.ragged
        || program.statements != program.stmts.len()
        || code.stopped_at.is_some()
        || code.exception_handler_count != 0
        || !code.exception_handlers.is_empty()
        || ssa.blocks().len() != 1
        || !ssa.phis().is_empty()
        || !matches!(program.stmts.first().map(|stmt| &stmt.kind), Some(StmtKind::ConstructorCall { target: ConstructorTarget::Super, args }) if args.is_empty())
        || !matches!(
            program.stmts.last().map(|stmt| &stmt.kind),
            Some(StmtKind::Return { value: None })
        )
    {
        no_candidate!();
    }
    let descriptor = match descriptor_facts(constructor_descriptor, DescriptorKind::Method) {
        Ok(descriptor) if constructor_descriptor.ends_with(b")V") => descriptor,
        _ => no_candidate!(),
    };
    if descriptor.parameters().len() != parameter_types.len() {
        no_candidate!();
    }
    let slots = match jarde_jvm::method_ir::parameter_positions(&descriptor, false) {
        Some(slots) if slots.len() == descriptor.parameters().len() => slots,
        _ => no_candidate!(),
    };
    let mut parameter_descriptors = std::collections::BTreeMap::new();
    for (component, slot) in descriptor.parameters().iter().zip(slots) {
        crate::stop::poll(budget, None)?;
        let Some(bytes) = component.bytes(constructor_descriptor) else {
            no_candidate!();
        };
        let Some(spelling) = jarde_reader::model::decode_mutf8_cow(bytes) else {
            no_candidate!();
        };
        if !parameter_types.contains_key(&slot) {
            no_candidate!();
        }
        parameter_descriptors.insert(slot, spelling.into_owned());
    }
    if parameter_descriptors.len() != parameter_types.len() {
        no_candidate!();
    }

    let init = prologues.record();
    let Some(init_bci) = init.bci else {
        no_candidate!();
    };
    let Some(declaring_class) = declaring_class else {
        no_candidate!();
    };
    if !init.presented
        || init.target != Some(ConstructorTarget::Super)
        || init.class.as_deref() != Some("java/lang/Object")
        || !init.declares_raw_class(declaring_class)
        || init_bci != program.stmts[0].origin.primary().bci()
    {
        no_candidate!();
    }
    let Some(Operation::Invoke(target)) = operations.get(init_bci) else {
        no_candidate!();
    };
    if target.kind() != crate::facts::InvokeKind::Special
        || target.owner() != "java/lang/Object"
        || target.name() != "<init>"
        || target.descriptor() != "()V"
        || target.is_interface_reference()
    {
        no_candidate!();
    }

    let expected_instruction_count = field_count.saturating_mul(3).saturating_add(3);
    if code.instructions.len() != expected_instruction_count
        || ssa.blocks()[0].instructions().len() != expected_instruction_count
        || ssa.effects().instructions().len() != expected_instruction_count
        || operations.iter().count() != expected_instruction_count
    {
        no_candidate!();
    }
    let mut seen_bcis = std::collections::BTreeSet::new();
    for (index, ((raw, instruction), effect)) in code
        .instructions
        .iter()
        .zip(ssa.blocks()[0].instructions())
        .zip(ssa.effects().instructions())
        .enumerate()
    {
        crate::stop::poll(budget, Some(raw.bci))?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(raw.bci),
        )?;
        if raw.bci != instruction.bci()
            || raw.bci != effect.bci()
            || raw.opcode != instruction.opcode()
            || raw.opcode != effect.opcode()
            || !seen_bcis.insert(raw.bci)
            || !effect.handlers().is_empty()
            || effect.may_throw() != matches!(raw.opcode, 0xb7 | 0xb5)
            || (index == 0 && raw.opcode != 0x2a)
            || (index == 1 && raw.opcode != 0xb7)
            || (index + 1 == expected_instruction_count && raw.opcode != 0xb1)
        {
            no_candidate!();
        }
    }
    let instructions = ssa.blocks()[0].instructions();
    let [(Slot::Local(0), entry_this)] = instructions[0].reads() else {
        no_candidate!();
    };
    let [(Slot::Stack(0), uninitialized_this)] = instructions[0].writes() else {
        no_candidate!();
    };
    let [(Slot::Local(0), initialized_this)] = instructions[1].writes() else {
        no_candidate!();
    };
    if !matches!(
        ssa.value(*entry_this).def(),
        Definition::Entry {
            slot: Slot::Local(0),
            ..
        }
    ) || !matches!(
        operations.get(code.instructions[0].bci),
        Some(Operation::Load { slot: 0 })
    ) || !matches!(operations.get(init_bci), Some(Operation::Invoke(actual)) if actual == target)
        || !matches!(instructions[1].reads(), [(Slot::Stack(0), value)] if value == uninitialized_this)
        || !matches!(ssa.value(*initialized_this).def(), Definition::Instruction { bci, .. } if *bci == init_bci)
    {
        no_candidate!();
    }

    let mut parameters = Vec::with_capacity(parameter_types.len());
    for slot in parameter_types.keys() {
        crate::stop::poll(budget, None)?;
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            None,
        )?;
        let Some(name) = names.whole(*slot) else {
            no_candidate!();
        };
        parameters.push((*slot, name.text().to_owned()));
    }
    let parameter_names: std::collections::BTreeMap<_, _> = parameters
        .iter()
        .map(|(slot, name)| (*slot, name.as_str()))
        .collect();
    let mut field_writes = Vec::with_capacity(field_count);
    for field_index in 0..field_count {
        let stmt = &program.stmts[field_index + 1];
        let base = field_index * 3 + 2;
        let receiver_load = &instructions[base];
        let parameter_load = &instructions[base + 1];
        let field_instruction = &instructions[base + 2];
        let receiver_bci = code.instructions[base].bci;
        let parameter_bci = code.instructions[base + 1].bci;
        let field_bci = code.instructions[base + 2].bci;
        if receiver_load.opcode() != 0x2a
            || !matches!(
                operations.get(receiver_bci),
                Some(Operation::Load { slot: 0 })
            )
            || !matches!(receiver_load.reads(), [(Slot::Local(0), value)] if *value == *initialized_this)
            || !matches!(receiver_load.writes(), [(Slot::Stack(_), _)])
        {
            no_candidate!();
        }
        let [(Slot::Local(parameter_slot), parameter_entry)] = parameter_load.reads() else {
            no_candidate!();
        };
        let Some(parameter_type) = parameter_types.get(parameter_slot) else {
            no_candidate!();
        };
        let Some(parameter_descriptor) = parameter_descriptors.get(parameter_slot) else {
            no_candidate!();
        };
        let expected_load = if *parameter_slot <= 3 {
            (match parameter_type {
                Type::Long => 0x1e,
                Type::Float => 0x22,
                Type::Double => 0x26,
                Type::Reference(_) => 0x2a,
                Type::Int | Type::Boolean | Type::Byte | Type::Char | Type::Short => 0x1a,
            }) + *parameter_slot as u8
        } else {
            match parameter_type {
                Type::Long => 0x16,
                Type::Float => 0x17,
                Type::Double => 0x18,
                Type::Reference(_) => 0x19,
                Type::Int | Type::Boolean | Type::Byte | Type::Char | Type::Short => 0x15,
            }
        };
        if parameter_load.opcode() != expected_load
            || !matches!(operations.get(parameter_bci), Some(Operation::Load { slot }) if slot == parameter_slot)
            || !matches!(ssa.value(*parameter_entry).def(), Definition::Entry { slot: Slot::Local(entry_slot), .. } if entry_slot == parameter_slot)
            || !matches!(parameter_load.writes(), [(Slot::Stack(_), parameter_value)]
                if ssa.value(*parameter_value).uses().len() == 1
                    && ssa.value(*parameter_value).uses()[0].bci() == Some(field_bci))
        {
            no_candidate!();
        }
        let Some(Operation::Field {
            access: FieldAccess::Write,
            is_static: false,
            owner,
            name,
            descriptor,
        }) = operations.get(field_bci)
        else {
            no_candidate!();
        };
        if owner.0.as_slice() != declaring_class
            || descriptor != &JvmBytes::from_unicode(parameter_descriptor)
            || field_instruction.opcode() != 0xb5
            || !field_instruction.writes().is_empty()
            || field_instruction.reads().len() != 2
        {
            no_candidate!();
        }
        let [(Slot::Stack(_), receiver_value)] = receiver_load.writes() else {
            no_candidate!();
        };
        let [(Slot::Stack(_), parameter_value)] = parameter_load.writes() else {
            no_candidate!();
        };
        if !field_instruction
            .reads()
            .iter()
            .any(|(_, value)| value == receiver_value)
            || !field_instruction
                .reads()
                .iter()
                .any(|(_, value)| value == parameter_value)
        {
            no_candidate!();
        }
        let StmtKind::FieldAssign {
            receiver: Some(receiver),
            name: ast_name,
            op: crate::ast::AssignOp::Assign,
            value,
        } = &stmt.kind
        else {
            no_candidate!();
        };
        let Some(parameter_name) = parameter_names.get(parameter_slot).copied() else {
            no_candidate!();
        };
        if &JvmBytes::from_unicode(ast_name) != name
            || stmt.origin.primary().bci() != field_bci
            || !matches!(&receiver.kind, crate::ast::ExprKind::Local(local) if local == "this")
            || receiver.origin.primary().bci() != receiver_bci
            || !matches!(&value.kind, crate::ast::ExprKind::Local(local) if local == parameter_name)
            || value.origin.primary().bci() != parameter_bci
        {
            no_candidate!();
        }
        field_writes.push(GenericConstructorFieldWrite {
            bci: field_bci,
            owner: owner.clone(),
            name: name.clone(),
            descriptor: descriptor.clone(),
            parameter_slot: *parameter_slot,
        });
    }
    if instructions.last().is_none_or(|instruction| {
        instruction.opcode() != 0xb1
            || !instruction.reads().is_empty()
            || !instruction.writes().is_empty()
            || !matches!(
                operations.get(code.instructions.last().map(|raw| raw.bci).unwrap_or(0)),
                Some(Operation::Return)
            )
    }) {
        no_candidate!();
    }
    if code.instructions.last().map(|instruction| instruction.bci)
        != program.stmts.last().map(|stmt| stmt.origin.primary().bci())
    {
        no_candidate!();
    }
    Ok(Some(GenericConstructorCandidate {
        parameters,
        forwarded_parameter_slots: Vec::new(),
        field_writes,
        init,
        #[cfg(any(test, feature = "test-support"))]
        observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
    }))
}

fn anonymous_constructor_initializer_bci(
    program: &build::Program,
    ssa: &SsaTable,
    operations: &Operations,
    code: &jarde_reader::classfile::MethodCodeFacts,
    budget: &mut Budget,
) -> Result<Option<ClassSourceAnonymousConstructorInitializer>, StopReason> {
    crate::stop::poll(budget, None)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        4,
        None,
    )?;
    if program.ragged
        || program.stmts.len() != 3
        || program.statements != 3
        || code.stopped_at.is_some()
        || code.exception_handler_count != 0
        || !code.exception_handlers.is_empty()
        || code.instructions.len() != 5
        || ssa.blocks().len() != 1
        || !ssa.phis().is_empty()
        || operations.iter().count() != 5
    {
        return Ok(None);
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
        12,
        None,
    )?;
    let [
        crate::ast::Stmt {
            kind:
                StmtKind::ConstructorCall {
                    target: ConstructorTarget::Super,
                    args,
                },
            origin: super_origin,
            ..
        },
        crate::ast::Stmt {
            kind:
                StmtKind::FieldAssign {
                    receiver: Some(receiver),
                    name,
                    op: AssignOp::Assign,
                    value,
                },
            origin: write_origin,
            ..
        },
        crate::ast::Stmt {
            kind: StmtKind::Return { value: None },
            ..
        },
    ] = program.stmts.as_slice()
    else {
        return Ok(None);
    };
    if !args.is_empty()
        || super_origin.primary().bci() != code.instructions[1].bci
        || write_origin.primary().bci() != code.instructions[3].bci
        || !matches!(value.kind, ExprKind::Integer(1))
        || value.origin.primary().bci() != code.instructions[2].bci
        || !matches!(receiver.kind, ExprKind::Path(_))
    {
        return Ok(None);
    }
    let expected = [0x2a, 0xb7, 0x04, 0xb3, 0xb1];
    let physical = &code.instructions;
    let ssa_instructions = ssa.blocks()[0].instructions();
    let effects = ssa.effects().instructions();
    if physical.len() != expected.len()
        || ssa_instructions.len() != physical.len()
        || effects.len() != physical.len()
        || physical
            .iter()
            .zip(ssa_instructions)
            .any(|(raw, instruction)| {
                raw.bci != instruction.bci() || raw.opcode != instruction.opcode()
            })
        || physical.iter().zip(effects).any(|(raw, effect)| {
            raw.bci != effect.bci()
                || raw.opcode != effect.opcode()
                || !effect.handlers().is_empty()
        })
        || physical
            .iter()
            .zip(expected)
            .any(|(instruction, opcode)| instruction.opcode != opcode)
    {
        return Ok(None);
    }
    let [
        Operation::Load { slot: 0 },
        Operation::Invoke(target),
        Operation::Push(ConstantValue::Int(1)),
        Operation::Field {
            access: FieldAccess::Write,
            is_static: true,
            owner,
            name: field_name,
            descriptor,
        },
        Operation::Return,
    ] = code
        .instructions
        .iter()
        .map(|instruction| operations.get(instruction.bci))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
        .as_slice()
    else {
        return Ok(None);
    };
    if target.kind() != crate::facts::InvokeKind::Special
        || target.name() != "<init>"
        || target.descriptor() != "()V"
        || target.owner() == "java/lang/Object"
        || target.is_interface_reference()
        || descriptor.0.as_slice() != b"I"
        || JvmBytes::from_unicode(name) != *field_name
        || receiver_text(receiver).as_deref()
            != owner
                .to_unicode()
                .map(|name| name.replace('/', "."))
                .as_deref()
    {
        return Ok(None);
    }
    let instructions = ssa.blocks()[0].instructions();
    if !matches!(instructions[0].reads(), [(Slot::Local(0), _)])
        || !matches!(instructions[0].writes(), [(Slot::Stack(0), _)])
        || !matches!(instructions[1].reads(), [(Slot::Stack(0), _)])
        || !matches!(instructions[2].reads(), [])
        || !matches!(instructions[2].writes(), [(Slot::Stack(0), _)])
        || !matches!(instructions[3].reads(), [(Slot::Stack(0), _)])
        || !instructions[3].writes().is_empty()
        || !instructions[4].reads().is_empty()
        || !instructions[4].writes().is_empty()
    {
        return Ok(None);
    }
    Ok(Some(ClassSourceAnonymousConstructorInitializer {
        bci: code.instructions[3].bci,
        super_owner: target.raw_owner().clone(),
        owner: owner.clone(),
        name: field_name.clone(),
        descriptor: descriptor.clone(),
    }))
}

fn receiver_text(expression: &Expr) -> Option<String> {
    match &expression.kind {
        ExprKind::Path(path) => Some(path.clone()),
        _ => None,
    }
}

/// The same recovery for the class-source assembler, with same-run class-source sidecars.
/// Ordinary method recovery uses the same kernel without a class-source collector.
#[doc(hidden)]
pub fn recover_for_class_source(
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
    options: ClassSourceOptions,
    gate: Option<EvidenceGate<'_>>,
) -> ClassSourceRecovery {
    recover_class_source_inner(request, budget, options, gate)
}

/// The kernel behind both class-source entries: one collector, one recovery run, and the
/// candidates that run proved. Whether the request was checked against its analysis is the
/// caller's distinction — the preview entry above, or [`VerifiedRecoveryRequest::recover_class`].
fn recover_class_source_inner(
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
    options: ClassSourceOptions,
    gate: Option<EvidenceGate<'_>>,
) -> ClassSourceRecovery {
    let mut collector = ClassSourceCollector {
        options,
        candidates: ClassSourceCandidates::default(),
    };
    let report = recover_inner(request, budget, Some(&mut collector), gate);
    if !report.produced() || !matches!(&report.execution, ExecutionReport::Complete { .. }) {
        // The enum prefix's independently proved refusal path may consume its initializer facts.
        let initializer = if request
            .facts
            .method()
            .declaring_class()
            .is_some_and(|class| class.access_flags() & ACC_ENUM != 0)
        {
            collector.candidates.initializer.take()
        } else {
            None
        };
        collector.candidates = ClassSourceCandidates {
            initializer,
            ..ClassSourceCandidates::default()
        };
    }
    ClassSourceRecovery {
        report,
        candidates: collector.candidates,
    }
}

/// The header backend of the direct recovery path.
///
/// A direct [`RecoveryRequest`] states no resolution environment: there is no snapshot, loader
/// graph or platform archive this entry may read. Every physical header lookup is therefore a
/// clean `Missing`, and the only proofs the relation walk can reach are the platform's own
/// closed rows (the transcribed release hierarchy the assignability predicates own) inside the
/// walk's single declared domain. A pair that needs a snapshot header keeps its typed `Missing`
/// — exactly the refusal the walk states for it.
struct DirectPathHeaderReads {
    loader: LoaderId,
}

impl crate::source_proof::RecoveryHeaders for DirectPathHeaderReads {
    type Error = jarde_reader::error::Error;

    fn caller_loader(&self) -> &LoaderId {
        &self.loader
    }

    fn selected_from(
        &mut self,
        _initiating_loader: &LoaderId,
        _owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<
        crate::source_proof::DependencyResult<crate::source_proof::ReferenceClassHeader>,
        Self::Error,
    > {
        budget.poll()?;
        Ok(crate::source_proof::DependencyResult::Missing)
    }

    fn platform_unprovided(
        &mut self,
        _owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<bool, Self::Error> {
        budget.poll()?;
        Ok(true)
    }
}

/// The relation supply of the direct path: the same walk the Engine runs over this payload,
/// with every physical header lookup answered `Missing`. The payload's own invocation operands
/// and array-store shapes state the sites; the closed platform rows prove the pairs they name.
/// The walk's loader is the payload's own — the one loader the SSA values name, which is also
/// the value the array-store pair check compares against. A payload that names no single loader
/// runs under this entry's own inert name, whose array-store pairs the loader check then
/// declines; the call-site rows stay loader-free facts.
fn collect_reference_relations(
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
) -> std::result::Result<Vec<crate::report::ReferenceRelationInput>, jarde_reader::error::Error> {
    use jarde_jvm::method_ir::{RefType, Value};
    use jarde_reader::budget::CountedBudgetDimension;
    use jarde_reader::view::{
        DelegationPolicy, LoadDomain, ModuleMode, PhysicalScope, PhysicalView, RuntimeUncertainty,
        RuntimeView,
    };
    let ir = request.ir;
    let Some(declaration) = ir.declaration() else {
        return Ok(Vec::new());
    };
    let mut loaders = std::collections::BTreeSet::new();
    if let Some(ssa) = ir.ssa() {
        for (_, value) in ssa.values_with_ids() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            if let Value::Ref(RefType::Named { loader, .. }) = value.ty() {
                loaders.insert(loader.0.clone());
            }
        }
    }
    let loader = match loaders.len() {
        1 => LoaderId(loaders.into_iter().next().expect("exactly one loader")),
        _ => LoaderId("direct".to_owned()),
    };
    // The direct request states no loader graph: one clean parent-first class-path domain is the
    // whole namespace the walk sees, and every physical lookup inside it is answered `Missing`
    // by the backend above. The name never crosses a loader boundary and reaches no report field.
    let domain = LoadDomain {
        loader: loader.clone(),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: Vec::new(),
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let analysis = jarde_jvm::ir::MethodAnalysisRequest {
        environment: jarde_jvm::environment::ResolutionEnvironment {
            runtime: RuntimeView {
                physical: PhysicalView {
                    snapshot: jarde_reader::model::SnapshotId("direct".to_owned()),
                    scope: PhysicalScope::SnapshotAll,
                },
                profile: request.runtime_profile.clone(),
                load_domain: domain.clone(),
            },
            domains: vec![domain],
            providers: Vec::new(),
        },
        method: declaration.identity().clone(),
        stages: jarde_jvm::ir::AnalysisStage::ALL.to_vec(),
    };
    let mut headers = DirectPathHeaderReads { loader };
    crate::source_proof::prove_reference_relations(&analysis, ir, &mut headers, budget)
}

/// First segments the declared static branch spells at one exact canonical block and BCI.
///
/// The ordinary branch contributes nothing here. A unique binding whose method application,
/// parameters, or result carries a source type argument contributes the emitter's nested
/// spelling of that binding's lookup application. Ambiguous bindings and calls without that
/// proof contribute nothing, so a same-class ordinary call still has no owner.
fn proved_generic_static_owner_roots(
    types: &DeclaredGenericTypes,
    bci: u32,
    source_names: crate::names::SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<Vec<String>, StopReason> {
    let mut roots = std::collections::BTreeSet::new();
    for (block, candidate) in &types.members {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        let DeclaredGenericMemberTypes::Method {
            bci: member_bci,
            application,
            parameters,
            result,
            ..
        } = candidate
        else {
            continue;
        };
        if *member_bci != bci {
            continue;
        }
        let mut lookup_application = None;
        let mut ambiguous = false;
        for call in &types.unique_calls {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                1,
                Some(bci),
            )?;
            if call.bci == bci && &call.block == block {
                if lookup_application.is_some() {
                    ambiguous = true;
                    break;
                }
                lookup_application = Some(call.lookup_application);
            }
        }
        let Some(lookup_application) = lookup_application.filter(|_| !ambiguous) else {
            continue;
        };
        if !crate::generic_types::method_has_source_arguments(
            types,
            *application,
            parameters,
            *result,
            budget,
        )
        .map_err(|error| crate::stop::stop_from_error(budget, error, Some(bci)))?
        {
            continue;
        }
        let Some(owner) =
            crate::generic_types::spell_declared_type(types, lookup_application, budget)
                .map_err(|error| crate::stop::stop_from_error(budget, error, Some(bci)))?
        else {
            continue;
        };
        let Some(emitted) = crate::names::nested_member_reference_spelling(&owner, source_names)
        else {
            continue;
        };
        if let Some(root) = emitted.split('.').next() {
            roots.insert(root.to_owned());
        }
    }
    Ok(roots.into_iter().collect())
}

/// The first segment of the declaring type the declared static field branch spells at one BCI.
/// The caller keeps the pool owner's own root for both programs. A static binding's application or
/// source type carries a type argument under the same condition the Builder emits it, so its
/// spelling's first segment is reserved. A binding's `(block, bci)` comes from one actual canonical
/// SSA instruction and a BCI names one field instruction, so the BCI identifies the binding.
fn proved_generic_static_field_owner_root(
    types: &DeclaredGenericTypes,
    bci: u32,
    source_names: crate::names::SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<Option<String>, StopReason> {
    for (_, candidate) in &types.members {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            Some(bci),
        )?;
        let DeclaredGenericMemberTypes::Field {
            bci: member_bci,
            application,
            access_flags,
            ..
        } = candidate
        else {
            continue;
        };
        if *member_bci != bci || access_flags & crate::facts::ACC_STATIC == 0 {
            continue;
        }
        if !crate::generic_types::field_has_source_arguments(types, candidate, None, budget)
            .map_err(|error| crate::stop::stop_from_error(budget, error, Some(bci)))?
        {
            return Ok(None);
        }
        let Some(owner) = crate::generic_types::spell_declared_type(types, *application, budget)
            .map_err(|error| crate::stop::stop_from_error(budget, error, Some(bci)))?
        else {
            return Ok(None);
        };
        let Some(emitted) = crate::names::nested_member_reference_spelling(&owner, source_names)
        else {
            return Ok(None);
        };
        return Ok(emitted.split('.').next().map(str::to_owned));
    }
    Ok(None)
}

fn decide_method_names(
    parameters: u16,
    slots: u16,
    evidence: &[crate::names::SlotEvidence],
    receiver: bool,
    reserved_names: std::collections::BTreeSet<String>,
    budget: &mut Budget,
) -> Result<NameTable, StopReason> {
    NameTable::decide_with(
        parameters,
        slots,
        evidence,
        receiver,
        reserved_names,
        || {
            crate::stop::poll(budget, None)?;
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                None,
            )
        },
    )
}

fn recover_inner(
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
    mut class_source: Option<&mut ClassSourceCollector>,
    mut gate: Option<EvidenceGate<'_>>,
) -> RecoveryReport {
    let ast_retention = class_source
        .as_ref()
        .map_or(ClassSourceAstRetention::Required, |source| {
            source.options.ast_retention
        });
    let allow_array_constructor_method_references = class_source.is_none();
    let method = format!(
        "{}{}",
        request.facts.method().name(),
        request.facts.method().descriptor()
    );
    // The profile the presentation is written under, taken once: every path of this function —
    // including the ones that stop before any pass runs — echoes the request's own profile, so a
    // stopped report cannot claim a rule set the request did not declare.
    let profile = request.source_target;
    let runtime_profile = request.runtime_profile.clone();
    // The selection this run is presented under, taken once: every path below — the refusals, the
    // stopped reports and the report itself — echoes the request's own statement, so no report can
    // claim an evidence selection the request did not make.
    let selection = request.evidence.clone();
    let Some(canonical) = request.ir.canonical() else {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            StopReason::IrTableMissing { table: "canonical" },
            budget,
        );
    };
    let Some(frames) = request.ir.frames() else {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            StopReason::IrTableMissing { table: "frames" },
            budget,
        );
    };
    let Some(ssa) = request.ir.ssa() else {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            StopReason::IrTableMissing { table: "ssa" },
            budget,
        );
    };
    // The decode facts of the same run: the operations the presentation is written in, and the
    // exception table it states. A payload that holds a graph but no decode is not one run's
    // artifact (the graph is built from the decode), so this is a malformed payload rather than a
    // body without facts.
    let Some(code) = request.ir.code() else {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            StopReason::IrTableMissing { table: "code" },
            budget,
        );
    };
    // The request's own applicability check: a category this entry does not materialize, or a
    // driver range this body cannot support, is refused *before* anything is presented, with the
    // read this run already performed still charged. An unsupported or illegal selection is never
    // widened into a full-evidence delivery.
    if let Err(refusal) = selection.check(code) {
        return refused(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            refusal,
            budget,
        );
    }
    // The relations this entry states about its own payload. A request that carries a caller's
    // supply keeps it untouched; a direct request states none, so the walk over this payload —
    // every physical header lookup answered `Missing` — supplies the platform-row facts the
    // presentation consumes. A budget refusal here stops the run like any other proof.
    let collected_relations;
    let injected_request;
    let request: &RecoveryRequest<'_> = if request.reference_relations.is_empty() {
        match collect_reference_relations(request, budget) {
            Ok(relations) => {
                collected_relations = relations;
                injected_request = RecoveryRequest {
                    reference_relations: &collected_relations,
                    ..request.clone()
                };
                &injected_request
            }
            Err(error) => {
                let reason = crate::stop::stop_from_error(budget, error, None);
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    reason,
                    budget,
                );
            }
        }
    } else {
        request
    };
    // Compute core identity before source commitment, independently of optional evidence.
    let artifact_configuration = if gate.is_some() {
        match crate::artifact::ArtifactConfiguration::of(
            request,
            allow_array_constructor_method_references,
            budget,
        ) {
            Ok(configuration) => Some(configuration),
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    } else {
        None
    };
    let operations = Operations::of(code, request.ir.constant_pool());
    if let Some(field_uses_slot) = class_source
        .as_deref_mut()
        .map(|source| &mut source.candidates.enum_switch_field_uses)
    {
        let member = request
            .ir
            .declaration()
            .map(|declaration| declaration.identity().clone());
        let mut field_uses = Vec::new();
        for (bci, operation) in operations.iter() {
            if let Operation::Field {
                access,
                is_static,
                owner,
                name,
                descriptor,
            } = operation
            {
                if let Err(stop) = crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(*bci),
                ) {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
                if let Err(stop) = crate::stop::poll(budget, Some(*bci)) {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
                field_uses.push(ClassSourceEnumSwitchFieldUse {
                    member: member.clone(),
                    bci: *bci,
                    owner: owner.clone(),
                    name: name.clone(),
                    descriptor: descriptor.clone(),
                    is_static: *is_static,
                    write: *access == FieldAccess::Write,
                });
            }
        }
        *field_uses_slot = Some(field_uses);
    }
    if canonical.blocks().is_empty() {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            StopReason::IrTableMissing {
                table: "canonical blocks",
            },
            budget,
        );
    }
    let view = match NormalFlowView::build(canonical, budget) {
        Ok(view) => view,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // `MethodCodeFacts` describes only the Code attribute; a missing method flag must not be read
    // as proof that the JVM's implicit synchronized-method monitor is absent.
    let method_synchronized = request
        .facts
        .method()
        .access_flags()
        .map(|flags| flags & 0x0020 != 0);
    // The two-terminal-return claim may commit ownership only when the descriptor's own result
    // is `boolean` — the same reading of the descriptor the builder re-checks (P3 1.4: an
    // `int` method's shared `iconst_0; ireturn` leaf belongs to the one-armed `if` walk).
    let return_is_boolean = request
        .facts
        .method()
        .return_type()
        .is_some_and(|ty| matches!(ty, crate::ast::Type::Boolean));
    // These plans depend only on this run's decoded SSA facts. Build them before Region because
    // Guard needs read-only access to verified construction sites while proving resource headers.
    // The field plan is handed the one receiver reading it cannot take itself: an element read's
    // type, which the array operand's own shape states and [`build`] reads (`element_receiver_type`).
    let baseline_declared_types = class_source
        .is_none()
        .then_some(request.declared_types)
        .flatten();
    let element_receiver_type = |value| build::element_receiver_type(ssa, &operations, value);
    let fields = match field::plan(
        ssa,
        &operations,
        &element_receiver_type,
        field::FieldPlanContext {
            declaring: request.facts.method().declaring_class(),
            method_name: request.facts.method().raw_name().0.as_slice(),
            method_descriptor: request.facts.method().raw_descriptor().0.as_slice(),
            class_fields: request.ir.class_fields(),
            superclass_writes: request.superclass_field_writes,
            declared_types: baseline_declared_types,
        },
        budget,
    ) {
        Ok(fields) => fields,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // The copies whose consumers are field instructions (`recover-chained-field-assignment`): the
    // chained field assignment's copies and the receiver copies of the compound assignments the
    // update rule does not present. Read before the concatenation rule, which admits the instance a
    // receiver copy carries through a chain — the field's own `+=` shape.
    let field_copies = match build::FieldCopies::prove(
        ssa,
        canonical,
        &operations,
        &fields,
        request.facts.method().has_receiver(),
        budget,
    ) {
        Ok(field_copies) => field_copies,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    let mut chains = match concat::plan_with_ordered_field_operands(
        ssa,
        canonical,
        &operations,
        &field_copies,
        &fields,
        code,
        budget,
    ) {
        Ok(chains) => chains,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    if let Err(stop) = chains.plan_indy_sites(
        ssa,
        &operations,
        request.ir.bootstrap_methods(),
        request.ir.constant_pool(),
        budget,
    ) {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            stop,
            budget,
        );
    }
    let reserved_for_arrays = chains.owned();
    let array_composition = init::ArrayCompositionContext {
        chains: &chains,
        reserved: reserved_for_arrays,
        member_targets: request.member_inner_targets,
        method: request.facts.method(),
        code,
    };
    let mut array_initializers = match build::ArrayInitializers::prove_with_composition(
        ssa,
        &operations,
        &fields,
        Some(&array_composition),
        budget,
    ) {
        Ok(arrays) => arrays,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    let sites = match init::sites_after_array_composition(
        init::SitesContext {
            ssa,
            operations: &operations,
            chains: &chains,
            reserved: chains.owned(),
            fields: &fields,
            member_targets: request.member_inner_targets,
            method: request.facts.method(),
            code,
        },
        &mut array_initializers,
        budget,
    ) {
        Ok(sites) => sites,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // A restart loop, synthetic MatchException accessor handler, or sealed exhaustive
    // `MatchException(null, null)` default needs a certificate before ordinary Region recovery.
    // Acyclic handler-free non-sealed switches keep their existing proof and budget point after naming.
    let guarded_switch = if profile == SourceTarget::JAVA_21
        && (view.cyclic_blocks() != 0
            || !code.exception_handlers.is_empty()
            || !request.sealed_selectors.is_empty())
    {
        match build::guarded_type_switch_for_source(
            request.ir,
            request.facts.method(),
            request.record_pattern_targets,
            request.sealed_selectors,
            request.pool_spelled_members,
            budget,
        ) {
            Ok(proof) => proof,
            Err(stop) => {
                return stopped(method, profile, runtime_profile, &selection, stop, budget);
            }
        }
    } else {
        None
    };
    let mut recovered: Recovered = match crate::region::recover(
        crate::region::RegionRecoveryInput {
            canonical,
            view: &view,
            ssa,
            operations: &operations,
            pool: request.ir.constant_pool(),
            chains: &chains,
            sites: &sites,
            code,
            method_synchronized,
            return_is_boolean,
            profile: &request.source_target,
            guarded_type_switch: guarded_switch.as_ref(),
        },
        budget,
    ) {
        Ok(recovered) => recovered,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    if let Err(stop) = crate::region::project_string_switches(&mut recovered, request.ir, budget) {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            stop,
            budget,
        );
    }
    // The slots the names are decided for are the body's own local slots: the frames table states
    // how many there are, and a local the debug metadata never named still needs a name.
    let slots = u16::try_from(frames.locals_slots()).unwrap_or(u16::MAX);
    // Which *variable* each slot holds, before any name is decided (P3 3.4): either disjoint LVT
    // records or a narrow SSA/CFG lifetime proof may split one physical slot. An unnamed segment
    // receives an ordinal name below. Guard-header slots keep their own declaration rule.
    let reuse = match reuse::plan(
        ssa,
        canonical,
        &operations,
        &recovered.regions,
        reuse::ReuseSlotInputs {
            slots,
            parameters: request.facts.method().parameters(),
            debug: request.facts.debug_locals(),
            resources: &build::resource_slots(&recovered.regions),
        },
        budget,
    ) {
        Ok(reuse) => reuse,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // Field declarations are borrowed from the same class facts as the body. The field plan keeps
    // the proof that lets a blank same-class static final write lose its qualifier, and the same
    // proof supplies the names the local naming walk must reserve.
    let mut reserved_names = match fields.simple_static_final_names(budget) {
        Ok(names) => names,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // The declaration plan is the same one emission reads. Its source-name context is what
    // `put_type` applies to a field owner path, so a stated member `Top$Inner` is reserved as
    // the emitted `Top`, not the binary spelling.
    let declaration = declaration::plan(request.facts.method(), request.source_target);
    // A static member of another type is spelled with its type path. Its first component must
    // remain a type/package name in Java expression context, rather than becoming a generated
    // parameter or local with the same spelling (`arg0.pick()` is otherwise an instance call).
    // An external static call — declaring name differs from the pool owner, the builder's own
    // comparison — reserves the first segment of the path the call writes and `put_type` emits:
    // the agreed member source name or the pool spelling, then the declaring class's nested-member
    // spelling. A legal `$` stays in that segment unless a stated member row turns it into a dot.
    // Same-class ordinary calls and a run with no declaring class emit no owner path. A static
    // call, same-class or external, reserves the declared branch's owner only when this run proves
    // one exact canonical block+BCI binding and the renderer will write that explicit source owner.
    // The external ordinary branch still reserves its pool path as well: both programs share this
    // name table, and only the declared program spells the lookup application. A static field takes
    // the first segment of the owner path emission writes: the claim's `spelled_owner()`, then the
    // same nested-member spelling as `put_type`. An unclaimed field and a bare simple static-final
    // write emit no owner path. A claimed static field with a bound generic emission also reserves
    // the first segment of the declaring type the declared program spells.
    let source_names = declaration
        .declaration()
        .map(crate::declaration::Declaration::source_names)
        .unwrap_or_default();
    for (bci, operation) in operations.iter() {
        let owner = match operation {
            Operation::Invoke(target) if target.kind() == crate::facts::InvokeKind::Static => {
                target.raw_owner().to_unicode()
            }
            Operation::Field {
                is_static: true,
                owner,
                ..
            } => owner.to_unicode(),
            _ => None,
        };
        let Some(_owner) = owner else {
            continue;
        };
        if let Err(stop) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(*bci),
        ) {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
        let root = match operation {
            Operation::Invoke(target) => {
                let Some(declaring) = request.facts.method().declaring_class() else {
                    continue;
                };
                if let Some(types) = request.declared_types {
                    let roots = match proved_generic_static_owner_roots(
                        types,
                        *bci,
                        source_names,
                        budget,
                    ) {
                        Ok(roots) => roots,
                        Err(stop) => {
                            return stopped(
                                method,
                                profile,
                                runtime_profile.clone(),
                                &selection,
                                stop,
                                budget,
                            );
                        }
                    };
                    for root in roots {
                        if crate::names::is_java_identifier(&root) {
                            reserved_names.insert(root);
                        }
                    }
                }
                if declaring.name() != target.owner() {
                    crate::build::static_call_owner_path(
                        request.member_inner_targets,
                        target.raw_owner(),
                        target.owner(),
                    )
                    .and_then(|spelled| {
                        crate::names::nested_member_reference_spelling(&spelled, source_names)
                            .and_then(|emitted| emitted.split('.').next().map(str::to_owned))
                    })
                } else {
                    None
                }
            }
            Operation::Field {
                is_static: true, ..
            } => {
                if fields.simple_static_final_write(*bci) {
                    None
                } else {
                    let claim = fields.claim(*bci);
                    if let (Some(types), Some(_)) = (request.declared_types, claim) {
                        match proved_generic_static_field_owner_root(
                            types,
                            *bci,
                            source_names,
                            budget,
                        ) {
                            Ok(root) => {
                                if let Some(root) =
                                    root.filter(|root| crate::names::is_java_identifier(root))
                                {
                                    reserved_names.insert(root);
                                }
                            }
                            Err(stop) => {
                                return stopped(
                                    method,
                                    profile,
                                    runtime_profile.clone(),
                                    &selection,
                                    stop,
                                    budget,
                                );
                            }
                        }
                    }
                    claim.and_then(|(evidence, _)| {
                        let spelled = evidence.spelled_owner()?;
                        let emitted =
                            crate::names::nested_member_reference_spelling(&spelled, source_names)?;
                        emitted.split('.').next().map(str::to_owned)
                    })
                }
            }
            _ => None,
        };
        if let Some(root) = root.filter(|root| crate::names::is_java_identifier(root)) {
            reserved_names.insert(root);
        }
    }
    // Slot 0 holds the receiver (JVMS 4.10.1.9) only when the member's own flags say so. Each
    // actual spelling candidate, including a collision suffix attempt, is charged before the walk
    // considers it. The method has no single BCI that owns its slot names.
    let names = match decide_method_names(
        request.facts.method().parameters(),
        slots,
        reuse.evidence(),
        request.facts.method().has_receiver(),
        reserved_names,
        budget,
    ) {
        Ok(names) => names,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // The two shapes this run decides *before* a single statement is written, each from this run's
    // own tables: the concatenation chains the body builds (P3 2.2) and the bridge verdict for the
    // member itself, when its declaration or its body makes it one. Both are decisions about the
    // bytes, not about the text, which is why they are taken here and read by the builder.
    // Every plan below decides for every evidence selection: the premises are checked, the candidates
    // are verified or refused and the gaps are stated here, and none of these calls builds an owning
    // record. The records the request selected are materialized from these plans *after* the artifact
    // is committed (the evidence phase below), so a run that stops inside the evidence keeps its text.
    let bridge = bridge::plan(request.facts.method(), ssa, &operations);
    if let (Some(plan), Some(candidate_slot)) = (
        bridge.as_ref(),
        class_source
            .as_deref_mut()
            .map(|source| &mut source.candidates.bridge),
    ) {
        let member = request
            .subject
            .as_ref()
            .map(|subject| subject.method().clone())
            .or_else(|| {
                request
                    .ir
                    .declaration()
                    .map(|declaration| declaration.identity().clone())
            });
        let has_exception_handlers = request
            .ir
            .code()
            .is_none_or(|code| code.exception_handler_count != 0);
        *candidate_slot = Some(
            match plan.class_source_candidate(
                member,
                request.facts.method().access_flags(),
                has_exception_handlers,
                budget,
            ) {
                Ok(candidate) => candidate,
                Err(stop) => {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
            },
        );
    }
    // The four shapes P3 2.3 reads — each decided before a statement is written, each from this run's
    // own tables. `field@1` is decided **before** `new@1`, because a construction site's only question
    // about a field access is whether that access is a place the instance is written into, and the
    // answer is that rule's own claim: the site plan reads the verdict instead of guessing it from the
    // opcode (P3 2c.26). The order is a dependency, not a preference — nothing either plan decides is
    // read by the other in the other direction.
    //
    // The construction sites reserve the concatenation chains' instructions, because one instruction
    // is never two shapes: the allocation a verified chain builds is written inside the `+` expression
    // and not a second time as a `new`.
    if let Some(output) = class_source
        .as_deref_mut()
        .map(|source| &mut source.candidates.anonymous_allocations)
    {
        let member = request
            .subject
            .as_ref()
            .map(|subject| subject.method().clone())
            .or_else(|| {
                request
                    .ir
                    .declaration()
                    .map(|declaration| declaration.identity().clone())
            });
        if let Some(member) = member {
            if let Err(stop) = crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
                None,
            ) {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
            let raw_new_count = code
                .instructions
                .iter()
                .filter(|item| item.opcode == 0xbb)
                .count();
            let mut allocations = Vec::with_capacity(sites.allocation_candidates().len());
            for candidate in sites.allocation_candidates() {
                if let Err(stop) = crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(candidate.head),
                ) {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
                if let Err(stop) = crate::stop::poll(budget, Some(candidate.head)) {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
                let site = sites.site_at_head(candidate.head);
                let argument_parameter_slots = site.map_or_else(Vec::new, |site| {
                    site.arguments
                        .iter()
                        .map(|bci| {
                            anonymous_direct_double_parameter_slot(ssa, *bci, site.constructor)
                        })
                        .collect()
                });
                allocations.push(AnonymousAllocationCandidate {
                    member: member.clone(),
                    head_bci: candidate.head,
                    class: candidate.class.clone(),
                    verified: candidate.verified && site.is_some(),
                    constructor_bci: site.map(|site| site.constructor),
                    argument_bcis: site.map_or_else(Vec::new, |site| site.arguments.clone()),
                    argument_parameter_slots,
                    #[cfg(any(test, feature = "test-support"))]
                    observation: crate::observation::Token::new(
                        crate::observation::Kind::Candidate,
                    ),
                });
            }
            *output = Some(AnonymousAllocationScan {
                complete: code.stopped_at.is_none() && raw_new_count == allocations.len(),
                allocations,
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
            });
        }
    }
    let prologues = init::prologue(ssa, &operations, request.facts.method());
    let enums = enumswitch::plan(ssa, &operations);
    // `declaration` was read before naming. It decides the artifact's envelope and does not
    // decide a statement.
    // The type each parameter slot holds, as the member's own **descriptor** states it (P3-R5): the
    // frames cannot tell a `boolean` parameter from an `int` one, and the descriptor can.
    let parameter_types = request.facts.method().parameter_types();
    // The same reading for the **return** position: the type this member's own signature returns,
    // which decides both the boolean shape (`(I)Z`, `()Z` and the rest of the descriptor spellings
    // are the same fact) and the conversion every other `return` type requires of its value. The
    // builder reads it as this run's fact — like the parameter types, it is derived here rather than
    // re-read out of a descriptor inside the layer that writes the statements.
    let return_type = request.facts.method().return_type();
    let type_switch = if guarded_switch.is_some() {
        guarded_switch
    } else if profile == SourceTarget::JAVA_21 {
        match crate::typeswitch::prove_type_switch_body(request.ir, budget) {
            Ok(Some(proof)) => Some(proof),
            Ok(None) => match build::general_type_switch_for_source(
                request.ir,
                request.facts.method(),
                request.record_pattern_targets,
                request.sealed_selectors,
                request.pool_spelled_members,
                budget,
            ) {
                Ok(proof) => proof,
                Err(stop) => {
                    return stopped(method, profile, runtime_profile, &selection, stop, budget);
                }
            },
            Err(stop) => {
                return stopped(method, profile, runtime_profile, &selection, stop, budget);
            }
        }
    } else {
        None
    };
    let build_program = |fields: &field::Plan, declared_types, budget: &mut Budget| {
        build::build(
            canonical,
            ssa,
            &operations,
            build::Inputs {
                code,
                pool: request.ir.constant_pool(),
                bootstrap: request.ir.bootstrap_methods(),
                profile: request.source_target,
                type_switch: type_switch.as_ref(),
                runtime_release: request.runtime_profile.java_release,
                parameters: request.facts.method().parameters(),
                has_receiver: request.facts.method().has_receiver(),
                parameter_types: &parameter_types,
                return_type: return_type.clone(),
                method_access_flags: request.facts.method().access_flags(),
                debug_locals: request.facts.debug_locals(),
                names: &names,
                reuse: &reuse,
                chains: &chains,
                field_copies: &field_copies,
                members: request.members,
                member_inner_targets: request.member_inner_targets,
                typed_functional_target: request.typed_functional_target,
                interface_super_calls: request.interface_super_calls,
                reference_overload_calls: request.reference_overload_calls,
                reference_relations: request.reference_relations,
                declared_types,
                captured_outer_reads: request.captured_outer_reads,
                outer_super_calls: request.outer_super_calls,
                direct_super_init_calls: if request.declared_types.is_none() {
                    request.direct_super_init_calls
                } else {
                    &[]
                },
                // The declaring class's own member rows, in the spelling the pool names are compared
                // with: the structural-reflection refusal reads them beside the literal's own class.
                source_names: request
                    .facts
                    .method()
                    .declaring_class()
                    .map(crate::facts::DeclaringClass::source_names)
                    .unwrap_or_default(),
                pool_spelled_members: request.pool_spelled_members,
                physical_method: request.ir.declaration().map(|member| member.identity()),
                // The class this body belongs to, as the run's own member declaration states it: the
                // fact a static call's pool owner is compared against, so that a call to this class is
                // written unqualified and a call to another class names it (P3 4.4). A run that read no
                // member declaration states none, and then no static call gains a qualifier.
                declaring_class: request
                    .facts
                    .method()
                    .declaring_class()
                    .map(|declaring| declaring.name()),
                direct_super_class: request.ir.direct_super_class(),
                direct_interfaces: request.ir.direct_interfaces(),
                class_methods: request.ir.class_methods(),
                class_fields: request.ir.class_fields(),
                class_attributes: request.ir.class_attributes(),
                bridge: bridge.as_ref(),
                sites: &sites,
                prologues: &prologues,
                fields,
                array_initializers: &array_initializers,
                enums: &enums,
                allow_array_constructor_method_references,
            },
            &recovered.regions,
            budget,
        )
    };
    let mut program = match build_program(&fields, baseline_declared_types, budget) {
        Ok(program) => program,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    let mut declared_program = if class_source.is_some() && request.declared_types.is_some() {
        let alternative = (|| {
            let fields = field::plan(
                ssa,
                &operations,
                &element_receiver_type,
                field::FieldPlanContext {
                    declaring: request.facts.method().declaring_class(),
                    method_name: request.facts.method().raw_name().0.as_slice(),
                    method_descriptor: request.facts.method().raw_descriptor().0.as_slice(),
                    class_fields: request.ir.class_fields(),
                    superclass_writes: request.superclass_field_writes,
                    declared_types: request.declared_types,
                },
                budget,
            )?;
            build_program(&fields, request.declared_types, budget)
        })();
        match alternative {
            Ok(program) if !program.ragged => Some(program),
            Ok(_) => None,
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    } else {
        None
    };
    let dead_loop_handler = match crate::guard::prove_dead_loop_transfer_handler(
        canonical,
        &view,
        ssa,
        &operations,
        code,
        &sites,
        &request.source_target,
        budget,
    ) {
        Ok(Some(proof)) => match build::project_dead_loop_transfer_handler(
            &mut recovered,
            &mut program,
            &proof,
            &view,
            budget,
        ) {
            Ok(true) => Some(proof),
            Ok(false) => None,
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        },
        Ok(None) => None,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    // Preserve only the demanded lambda candidate before closing source names. All other AST
    // consumers receive the same safe body as the public method entry.
    if let Some(lambda_helpers) = class_source
        .as_deref_mut()
        .map(|source| &mut source.candidates.lambda_helpers)
        && let (Some(member), Some(member_declaration)) = (
            request
                .ir
                .declaration()
                .map(|member| member.identity().clone()),
            request.ir.declaration(),
        )
        && !program.lambdas.is_empty()
    {
        let exact_helpers = crate::lambda::synthetic_lambda_helper_candidates(request.ir);
        let projection = std::sync::Arc::new(LambdaHelperProjectionSource {
            program: program.clone(),
            facts: request.facts.clone(),
            declaration: declaration.declaration().cloned(),
            declared_types_cause: request.declared_types_cause,
            member: member.clone(),
        });
        let mut candidates = Vec::new();
        // The same-run helper one presented site names, when the bootstrap row states one.
        let helper_of_site = |site: &build::LambdaSite| {
            exact_helpers.iter().find(|helper| {
                helper.call_site == site.use_site
                    && helper.site_cp == site.site_cp
                    && helper.owner.0 == member_declaration.class_name().0
            })
        };
        // A virtual (kind 5) implementation is bound to whichever instance the site captured.
        // Only the arrow at this very site forwarding on the caller's own `this` makes it a
        // companion the inline and alias channels may take; another receiver owns no candidate.
        // The static and special kinds are admitted as before, without a walk: a kind 7
        // companion's `this` is proved where its body is inlined. One walk of this caller's
        // program answers every kind 5 site it presents — made once, and only when it presents
        // one: a kind 5 helper of a site this run did not present asks for nothing.
        let exact_this_sites = {
            let presented: Vec<_> = program.lambdas.iter().filter_map(&helper_of_site).collect();
            if presented
                .iter()
                .any(|helper| helper.implementation_kind == crate::lambda::REF_INVOKE_VIRTUAL)
            {
                match virtual_companions_forwarding_on_this(&program, &presented, budget) {
                    Ok(sites) => Some(sites),
                    Err(stop) => {
                        return stopped(
                            method,
                            profile,
                            runtime_profile.clone(),
                            &selection,
                            stop,
                            budget,
                        );
                    }
                }
            } else {
                None
            }
        };
        for site in &program.lambdas {
            let Some(helper) = helper_of_site(site) else {
                continue;
            };
            if helper.implementation_kind == crate::lambda::REF_INVOKE_VIRTUAL
                && !exact_this_sites
                    .as_ref()
                    .is_some_and(|sites| sites.contains(&(helper.call_site, helper.site_cp)))
            {
                continue;
            }
            let helper_identity = jarde_reader::model::PhysicalMethodId {
                owner: member.owner.clone(),
                name: helper.name.clone(),
                descriptor: helper.descriptor.clone(),
            };
            candidates.push(ClassSourceLambdaHelperCandidate {
                member: member.clone(),
                helper: helper_identity,
                helper_owner: helper.owner.clone(),
                bootstrap_index: helper.bootstrap_index,
                implementation_index: helper.implementation_index,
                use_site: helper.call_site,
                site_cp: helper.site_cp,
                implementation_kind: helper.implementation_kind,
                projection: projection.clone(),
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
            });
        }
        *lambda_helpers = Some(candidates);
    }
    if let Err(stop) = finalize_lambda_names(&mut program, budget) {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            stop,
            budget,
        );
    }
    if let Some(program) = &mut declared_program
        && let Err(stop) = finalize_lambda_names(program, budget)
    {
        return stopped(
            method,
            profile,
            runtime_profile.clone(),
            &selection,
            stop,
            budget,
        );
    }
    if let Some(collector) = class_source.as_deref_mut()
        && !program.ragged
        && request.declared_types.is_none()
        && !request.direct_super_init_calls.is_empty()
    {
        let member_id = request.ir.declaration().map(|member| member.identity());
        let mut counts: std::collections::BTreeMap<u32, (usize, bool)> =
            std::collections::BTreeMap::new();
        for call in request.direct_super_init_calls {
            counts.entry(call.bci).or_insert((0, true));
        }
        let mut visited_stmts = 0u64;
        for_each_statement(&program.stmts, &mut |statement| {
            visited_stmts = visited_stmts.saturating_add(1);
            if matches!(
                &statement.kind,
                StmtKind::ConstructorCall {
                    target: crate::ast::ConstructorTarget::Super,
                    ..
                }
            ) && let Some(bci) = statement.origin.direct_bci()
                && statement
                    .origin
                    .primary()
                    .method()
                    .is_none_or(|member| Some(member) == member_id)
                && let Some((matches, all_declared)) = counts.get_mut(&bci)
            {
                *matches = matches.saturating_add(1);
                *all_declared &= statement.declared_call;
            }
        });
        if let Err(stop) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            visited_stmts.saturating_add(request.direct_super_init_calls.len() as u64),
            None,
        ) {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
        collector.candidates.proved_direct_super_inits = counts
            .into_iter()
            .filter_map(|(bci, (matches, all_declared))| {
                (matches == 1 && all_declared).then_some(bci)
            })
            .collect();
    }
    // The AST is retained for three reasons, each a consumer that cannot re-derive it: the
    // class-source assembler's own full retention, the site scan's two statement shapes (the
    // companion-body projections read the node the scan found), and — since change
    // `recover-double-brace-allocation-site` — one verified allocation of a class's **own
    // anonymous child** (`X$N`), whose allocation point the double-brace presentation re-emits
    // wherever the statement sits (the site scan does not own the assignment position the static
    // initializer's field write is).
    if let Some(source) = class_source.as_deref_mut()
        && (ast_retention != ClassSourceAstRetention::Required
            || declared_program.is_some()
            || class_source_anonymous_site(&program).is_some()
            || allocates_an_anonymous_child(
                request,
                Some(&source.candidates.anonymous_allocations),
            ))
        && let Some(member) = request
            .ir
            .declaration()
            .map(|member| member.identity().clone())
    {
        let parameter_slots = request
            .ir
            .declaration()
            .and_then(|declaration| {
                let descriptor = descriptor_facts(
                    declaration.descriptor().0.as_slice(),
                    DescriptorKind::Method,
                )
                .ok()?;
                jarde_jvm::method_ir::parameter_positions(
                    &descriptor,
                    declaration.access_flags() & 0x0008 != 0,
                )
            })
            .unwrap_or_default();
        let parameter_names: Vec<Option<String>> = parameter_slots
            .iter()
            .map(|slot| {
                names
                    .whole(*slot)
                    .map(|rendered| rendered.text().to_owned())
            })
            .collect();
        let retain_complete_invocation_ast =
            ast_retention != ClassSourceAstRetention::Required || declared_program.is_some();
        if retain_complete_invocation_ast {
            let scan_items = u64::try_from(code.instructions.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(2);
            if let Err(stop) = crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                scan_items,
                code.instructions.first().map(|instruction| instruction.bci),
            ) {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
        let opcode_by_bci: std::collections::HashMap<u32, u8> = if retain_complete_invocation_ast {
            code.instructions
                .iter()
                .map(|instruction| (instruction.bci, instruction.opcode))
                .collect()
        } else {
            std::collections::HashMap::new()
        };
        let instruction_bcis: Vec<u32> = if retain_complete_invocation_ast {
            request
                .ir
                .code()
                .map(|code| {
                    code.instructions
                        .iter()
                        .map(|instruction| instruction.bci)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let instruction_opcodes: Vec<(u32, u8)> = if retain_complete_invocation_ast {
            code.instructions
                .iter()
                .map(|instruction| (instruction.bci, instruction.opcode))
                .collect()
        } else {
            Vec::new()
        };
        let call_targets: Vec<(u32, u8, crate::facts::CallTarget)> =
            if retain_complete_invocation_ast {
                operations
                    .iter()
                    .filter_map(|(bci, operation)| match operation {
                        Operation::Invoke(target) => {
                            let opcode = *opcode_by_bci.get(bci)?;
                            Some((*bci, opcode, target.clone()))
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
        let weight = if retain_complete_invocation_ast {
            program_node_count(&program)
                .saturating_add(u64::try_from(parameter_names.len()).unwrap_or(u64::MAX))
                .saturating_add(u64::try_from(instruction_bcis.len()).unwrap_or(u64::MAX))
                .saturating_add(u64::try_from(instruction_opcodes.len()).unwrap_or(u64::MAX))
                .saturating_add(u64::try_from(call_targets.len()).unwrap_or(u64::MAX))
        } else {
            2
        };
        if let Err(stop) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            weight,
            program
                .stmts
                .first()
                .map(|statement| statement.origin.primary().bci()),
        ) {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
        let anonymous_constructor_initializer_bci = if ast_retention == ClassSourceAstRetention::All
            && request.facts.method().raw_name().0 == b"<init>"
        {
            match anonymous_constructor_initializer_bci(&program, ssa, &operations, code, budget) {
                Ok(candidate) => candidate,
                Err(stop) => {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
            }
        } else {
            None
        };
        // Declared-header consumers need the same physical constructor witness as their
        // retained invocation AST, independently of optional presentation evidence.
        let generic_call_init = if retain_complete_invocation_ast
            && request.facts.method().raw_name().0 == b"<init>"
            && let Some(prologue) = prologues.prologue()
        {
            let record_cost = prologue
                .class
                .len()
                .saturating_add(prologue.declared.len())
                .saturating_add(1);
            if let Err(stop) = crate::stop::poll(budget, Some(prologue.bci)).and_then(|()| {
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(record_cost).unwrap_or(u64::MAX),
                    Some(prologue.bci),
                )?;
                // The retained witness owns its class and declaration strings.
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    u64::try_from(record_cost).unwrap_or(u64::MAX),
                    Some(prologue.bci),
                )
            }) {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
            Some(prologues.record())
        } else {
            None
        };
        let instance_field_write_evidence = if ast_retention == ClassSourceAstRetention::All
            && request.facts.method().raw_name().0 == b"<init>"
        {
            let mut evidence = Vec::new();
            let mut complete = true;
            for (bci, operation) in operations.iter() {
                if let Err(stop) = crate::stop::poll(budget, Some(*bci)).and_then(|()| {
                    crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(*bci),
                    )
                }) {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
                let crate::facts::Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    is_static: false,
                    ..
                } = operation
                else {
                    continue;
                };
                let Some((field, shape)) = fields.claim(*bci) else {
                    complete = false;
                    continue;
                };
                if !shape.writes() || field.is_static {
                    complete = false;
                    continue;
                }
                let item_cost = field
                    .owner
                    .0
                    .len()
                    .saturating_add(field.name.0.len())
                    .saturating_add(field.descriptor.0.len())
                    .saturating_add(1);
                if let Err(stop) = crate::stop::poll(budget, Some(*bci)).and_then(|()| {
                    crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::IrItems,
                        u64::try_from(item_cost).unwrap_or(u64::MAX),
                        Some(*bci),
                    )
                }) {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
                evidence.push(field.clone());
            }
            complete.then_some(evidence)
        } else {
            None
        };
        source.candidates.ast = Some(ClassSourceMethodAst {
            projection: std::sync::Arc::new(ClassSourceMethodAstSource {
                program: program.clone(),
                declared_types: None,
                declared_types_cause: request.declared_types_cause,
                member,
                declaring_class: request.facts.method().declaring_class().cloned(),
                parameter_names,
                parameter_slots,
                complete_code: request.ir.code().is_some_and(|code| {
                    matches!(code.execution, ExecutionReport::Complete { .. })
                        && code.stopped_at.is_none()
                }),
                has_exception_handlers: request.ir.code().is_some_and(|code| {
                    code.exception_handler_count != 0 || !code.exception_handlers.is_empty()
                }),
                instruction_count: request.ir.code().map_or(0, |code| code.instructions.len()),
                instruction_bcis,
                instruction_opcodes,
                call_targets,
                anonymous_constructor_initializer_bci,
                generic_call_init,
                instance_field_write_evidence,
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(
                    crate::observation::Kind::MethodAstSource,
                ),
            }),
        });
    }
    if let Some(collector) = class_source.as_deref_mut()
        && let (Some(program), Some(source), Some(types)) = (
            declared_program,
            collector.candidates.ast.as_ref(),
            request.declared_types,
        )
    {
        let cost = program_node_count(&program)
            .saturating_add(source.projection.instruction_bcis.len() as u64)
            .saturating_add(source.projection.instruction_opcodes.len() as u64)
            .saturating_add(source.projection.call_targets.len() as u64)
            .saturating_add(
                source
                    .projection
                    .generic_call_init
                    .as_ref()
                    .map_or(0, |record| {
                        1u64.saturating_add(
                            record.class.as_ref().map_or(0, |value| value.len() as u64),
                        )
                        .saturating_add(
                            record
                                .declared
                                .as_ref()
                                .map_or(0, |value| value.len() as u64),
                        )
                    }),
            )
            .saturating_add(types.types.len() as u64)
            .saturating_add(types.values.iter().flatten().map(Vec::len).sum::<usize>() as u64)
            .saturating_add(
                types
                    .runtime_values
                    .iter()
                    .flatten()
                    .map(Vec::len)
                    .sum::<usize>() as u64,
            )
            .saturating_add(types.members.len() as u64)
            .saturating_add(types.relations.len() as u64)
            .saturating_add(types.runtime_upcasts.len() as u64);
        if let Err(stop) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            cost,
            None,
        ) {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
        let mut projection = (*source.projection).clone();
        projection.program = program;
        projection.declared_types = Some(std::sync::Arc::new(types.clone()));
        collector.candidates.declared_ast = Some(ClassSourceMethodAst {
            projection: std::sync::Arc::new(projection),
        });
    }
    if let Some(slot) = class_source
        .as_deref_mut()
        .filter(|source| source.options.prove_generic_return)
        .map(|source| &mut source.candidates.generic_return)
    {
        let try_scope = if (code.exception_handler_count != 0
            || !code.exception_handlers.is_empty())
            && matches!(
                program.stmts.last().map(|statement| &statement.kind),
                Some(StmtKind::Return { value: None })
            ) {
            match crate::region::ordinary_try_list_scope(&recovered, canonical, code, budget) {
                Ok(scope) => scope,
                Err(stop) => {
                    return stopped(
                        method,
                        profile,
                        runtime_profile.clone(),
                        &selection,
                        stop,
                        budget,
                    );
                }
            }
        } else {
            None
        };
        match generic_return_candidate(
            GenericReturnProgramContext {
                program: &program,
                names: &names,
                ssa,
                operations: &operations,
                sites: &sites,
            },
            request,
            try_scope.as_ref(),
            budget,
        ) {
            Ok(candidate) => *slot = candidate,
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    }
    if let Some(slot) = class_source
        .as_deref_mut()
        .filter(|source| {
            source.options.prove_generic_return || source.options.prove_empty_constructor
        })
        .map(|source| &mut source.candidates.generic_constructor)
        && request.facts.method().raw_name().0 == b"<init>"
    {
        match generic_constructor_candidate(
            GenericConstructorCandidateInput {
                program: &program,
                names: &names,
                ssa,
                operations: &operations,
                code,
                prologues: &prologues,
                parameter_types: &parameter_types,
                constructor_descriptor: request.facts.method().raw_descriptor().0.as_slice(),
                declaring_class: request
                    .ir
                    .declaration()
                    .map(|declaration| declaration.class_name().0.as_slice()),
            },
            budget,
        ) {
            Ok(candidate) => *slot = candidate,
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    }
    if let Some(slot) = class_source
        .as_deref_mut()
        .and_then(|source| source.enum_constructor(request))
        && request.facts.method().raw_name().0 == b"<init>"
    {
        match class_enum_constructor_candidates(request, &program, &fields, code, budget) {
            Ok(candidates) => *slot = Some(candidates),
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    }
    if let Some(initializer) = class_source
        .as_deref_mut()
        .and_then(|source| source.initializer(request))
    {
        match class_initializer_candidates(request, &program, &fields, budget) {
            Ok(candidates) => *initializer = Some(candidates),
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    }
    if let Some(enum_switches) = class_source
        .as_deref_mut()
        .map(|source| &mut source.candidates.enum_switches)
    {
        let member = request
            .ir
            .declaration()
            .map(|declaration| declaration.identity().clone());
        match enums.class_source_candidates(ssa, &operations, member.clone(), budget) {
            Ok(mut candidates) => {
                if !candidates.is_empty() {
                    if let Err(stop) = crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::IrItems,
                        u64::try_from(program.statements.max(1)).unwrap_or(u64::MAX),
                        candidates.first().map(|candidate| candidate.switch_bci),
                    ) {
                        return stopped(
                            method,
                            profile,
                            runtime_profile.clone(),
                            &selection,
                            stop,
                            budget,
                        );
                    }
                    if let Err(stop) = crate::stop::poll(
                        budget,
                        candidates.first().map(|candidate| candidate.switch_bci),
                    ) {
                        return stopped(
                            method,
                            profile,
                            runtime_profile.clone(),
                            &selection,
                            stop,
                            budget,
                        );
                    }
                    let projection = std::sync::Arc::new(enumswitch::EnumSwitchProjectionSource {
                        program: program.clone(),
                        facts: request.facts.clone(),
                        declaration: declaration.declaration().cloned(),
                        declared_types_cause: request.declared_types_cause,
                        member,
                        projection_needles: Vec::new(),
                    });
                    for candidate in &mut candidates {
                        candidate.projection = Some(projection.clone());
                    }
                }
                *enum_switches = Some(candidates);
            }
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    }
    if let Some(array_constructors) = class_source
        .as_deref_mut()
        .map(|source| &mut source.candidates.array_constructors)
        && !program.array_constructor_sites.is_empty()
    {
        let Some(method_declaration) = request.ir.declaration() else {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                StopReason::IrTableMissing {
                    table: "declaration",
                },
                budget,
            );
        };
        let member = method_declaration.identity();
        let return_call =
            array_constructor_return_call(&program, code, &operations, method_declaration);
        if let Err(stop) = crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(program.statements.max(1))
                .unwrap_or(u64::MAX)
                .saturating_add(u64::from(return_call.is_some())),
            program
                .array_constructor_sites
                .first()
                .map(|site| site.use_site),
        ) {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
        if let Err(stop) = crate::stop::poll(
            budget,
            program
                .array_constructor_sites
                .first()
                .map(|site| site.use_site),
        ) {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
        // One physical site only. The pair does not depend on the tail call: the emission's
        // whole-tree occurrence check already makes the three operands exclusive.
        let later_assignment = match program.array_constructor_sites.as_slice() {
            [site] => {
                match array_constructor_later_assignment(
                    &program,
                    member,
                    LaterAssignmentContext {
                        operations: &operations,
                        reuse: &reuse,
                        names: &names,
                    },
                    site.use_site,
                    site.site_cp,
                    budget,
                ) {
                    Ok(later) => later,
                    Err(stop) => {
                        return stopped(
                            method,
                            profile,
                            runtime_profile.clone(),
                            &selection,
                            stop,
                            budget,
                        );
                    }
                }
            }
            _ => None,
        };
        let projection = std::sync::Arc::new(ArrayConstructorProjectionSource {
            program: program.clone(),
            return_call: return_call.cloned(),
            facts: request.facts.clone(),
            declaration: declaration.declaration().cloned(),
            declared_types_cause: request.declared_types_cause,
            member: member.clone(),
            later_assignment,
        });
        let exact_helpers = crate::lambda::array_helper_candidates(request.ir);
        let mut candidates = Vec::new();
        for site in &program.array_constructor_sites {
            // Both the proved site and this handle inventory come from request.ir. Each
            // instruction contributes at most one handle, so BCI/CP joins its raw target
            // without reconstructing physical name or descriptor bytes from source text.
            let Some(helper) = exact_helpers.iter().find(|helper| {
                helper.call_site == site.use_site
                    && helper.site_cp == site.site_cp
                    && &helper.owner == method_declaration.class_name()
            }) else {
                continue;
            };
            candidates.push(ClassSourceArrayConstructorCandidate {
                member: member.clone(),
                helper: jarde_reader::model::PhysicalMethodId {
                    owner: member.owner.clone(),
                    name: helper.name.clone(),
                    descriptor: helper.descriptor.clone(),
                },
                helper_owner: helper.owner.clone(),
                bootstrap_index: helper.bootstrap_index,
                implementation_index: helper.implementation_index,
                sites: vec![ArrayConstructorProjectionSite {
                    use_site: site.use_site,
                    site_cp: site.site_cp,
                    array_type: site.array_type.clone(),
                    target_type: site.target_type.clone(),
                    helper_name: helper.name.clone(),
                }],
                projection: projection.clone(),
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
            });
        }
        *array_constructors = Some(candidates);
    }
    // The identity of the body being presented, as the payload's own declaration states it: the
    // member every anchor of this artifact belongs to (P3 3.2). A run that read no member header
    // states none. Both emitter passes state it for the anchors that name no member of their own.
    let member = request
        .ir
        .declaration()
        .map(|declaration| declaration.identity());
    let needs_projection_proof =
        !request.projection_types.is_empty() || !request.member_inner_targets.is_empty();
    let projection_needles = if needs_projection_proof {
        match projection_needles(request, budget) {
            Ok(needles) => needles,
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    } else {
        Vec::new()
    };
    if !projection_needles.is_empty()
        && let Some(candidates) = class_source
            .as_deref_mut()
            .and_then(|source| source.candidates.enum_switches.as_mut())
        && let Some(first_projection) = candidates.first().and_then(|c| c.projection.as_ref())
    {
        let mut updated = (**first_projection).clone();
        updated.projection_needles = projection_needles.clone();
        let updated = std::sync::Arc::new(updated);
        for candidate in candidates.iter_mut() {
            candidate.projection = Some(updated.clone());
        }
    }
    let mut emitted: Emitted = match crate::emit::emit_for_projection(
        &program.stmts,
        request.facts,
        declaration.declaration(),
        member,
        &projection_needles,
        request.declared_types_cause,
        budget,
    ) {
        Ok(emitted) => emitted,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    let committed_presentations = match field::committed_presentations(
        &program,
        &fields,
        sites.conditional_constructor_bcis(),
        budget,
    ) {
        Ok(presentations) => presentations,
        Err(stop) => {
            return stopped(
                method,
                profile,
                runtime_profile.clone(),
                &selection,
                stop,
                budget,
            );
        }
    };
    if let Some(source) = class_source {
        // A non-constructor holds only the empty NotThisRule record. It has no owning
        // initialization facts to copy, so it does not pay for this constructor-only handoff.
        if prologues.answered() {
            let init_record_cost = prologues
                .prologue()
                .map(|prologue| prologue.class.len().saturating_add(prologue.declared.len()))
                .unwrap_or(0)
                .saturating_add(1);
            let charged = crate::stop::poll(budget, None).and_then(|()| {
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(init_record_cost).unwrap_or(u64::MAX),
                    None,
                )
            });
            if let Err(stop) = charged {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
        let init_record = prologues.record();
        match same_class_field_receiver_sites(
            FieldReceiverSitesInput {
                program: &program,
                fields: &fields,
                presented: committed_presentations.field_positions(),
                request,
                names: &names,
                reuse: &reuse,
                init_record: &init_record,
                operations: &operations,
                ssa,
            },
            budget,
        ) {
            Ok((receivers, accessors)) => {
                source.candidates.field_receivers = Some(receivers);
                source.candidates.field_write_accessors = Some(accessors);
            }
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        }
    }
    // What the artifact that was just committed holds. The classification is taken here, from the
    // emission itself, and not from the AST the build had produced: a statement that was built and
    // then never committed (the emitter stopped inside it) is not in any artifact, and the run that
    // stopped is classified by [`stopped`], which never asks this question.
    let content = content_of(&emitted);

    // The planes, each from its own input.
    let structured = recovered.is_structured() && !program.ragged;
    // One receipt of the child reasons `Region::fallbacks` already walks for the core
    // diagnostics. Obligations below borrow it instead of reading the region tree again.
    let region_fallbacks = recovered.fallbacks();
    let fallbacks: Vec<&'static str> = region_fallbacks.iter().map(FallbackReason::code).collect();
    let mut diagnostics = Vec::new();
    for reason in &region_fallbacks {
        diagnostics.push(diagnostic(
            reason.code(),
            DiagnosticSeverity::Warning,
            &reason.message(),
        ));
    }
    // The names the presentation could not write as the source spelled them: a core gap, stated in
    // every selection from the naming table itself. What it states is the count and the affected
    // slots — the alias the run wrote instead, and the raw spelling it could not write, are
    // NameDetails and are materialized only when the request selects them.
    let aliased_slots: Vec<String> = names
        .names()
        .filter(|name| name.aliased().is_some())
        .map(|name| format!("slot {}", name.slot()))
        .collect();
    if !aliased_slots.is_empty() {
        diagnostics.push(diagnostic(
            "jre_name_aliased",
            DiagnosticSeverity::Warning,
            &format!(
                "{} local name(s) could not be written as the source spelled them: {}",
                aliased_slots.len(),
                aliased_slots.join(", ")
            ),
        ));
    }
    diagnostics.push(diagnostic(
        "jre_recovery_produced",
        DiagnosticSeverity::Info,
        &format!(
            "{} region(s), {} statement(s), {} segment(s), {} byte(s) written from {} canonical block(s)",
            recovered.regions.len() + usize::from(dead_loop_handler.is_some()),
            program.statements,
            emitted.segments,
            emitted.written,
            recovered.blocks
        ),
    ));
    // The rule index: every rule that decided something about this body, each once, in the order
    // this layer reads them. It is rule evidence — a category the request selects or does not — and
    // it is read from the *plans*, so the driver range never changes it: a range selects records,
    // not the decisions they are written from, and the decisions are the same for every selection.
    let mut rules = if selection.requests(RecoveryEvidenceKind::RuleDetails) {
        recovered.rules()
    } else {
        Vec::new()
    };
    if selection.requests(RecoveryEvidenceKind::RuleDetails) {
        // A dynamic site is a rule's answer too: the decision names `lambda@1` whether it presented
        // the site or refused it, so the report's rule list states both. A body with no site names no
        // lambda rule, which is why the list is built from the plan rather than from a record table.
        let mut answered: Vec<RuleVersion> = Vec::new();
        if dead_loop_handler.is_some() {
            answered.push(crate::pass::FINALLY.rule());
        }
        if !program.lambdas.is_empty() {
            answered.push(crate::lambda::RULE);
        }
        if chains.answered() {
            answered.push(concat::RULE);
        }
        if !program.accessors.is_empty() {
            answered.push(crate::accessor::RULE);
        }
        if bridge.is_some() {
            answered.push(bridge::RULE);
        }
        if sites.answered() {
            answered.push(init::NEW_RULE);
        }
        if fields.answered() {
            answered.push(field::RULE);
        }
        if enums.answered() {
            answered.push(enumswitch::RULE);
        }
        if prologues.answered() {
            answered.push(init::INIT_RULE);
        }
        // The declaration rule is listed when it *read* a declaration: its output is the envelope
        // line, and a run that was not told the declaration facts wrote none. The refusal is not
        // invisible for that — the gap and its diagnostic name the rule — but a rule that concluded
        // nothing about these bytes is not a rule that produced this artifact.
        if declaration.declaration().is_some() {
            answered.push(declaration::RULE);
        }
        for rule in answered {
            if !rules.contains(&rule) {
                rules.push(rule);
            }
        }
    }
    // The refusals are diagnostics of their own: a site that was not presented says which link of
    // the chain failed, whether it was the class's table, the factory, the SAM's shape or a value
    // this layer may not replay (A04). Every one of them is stated from the *gap* the rule recorded
    // where it decided, so closing the rule records does not close the gaps.
    for gap in &program.lambda_refusals {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    let lambda_sites = program.lambdas_presented + count_of(program.lambda_refusals.len());
    if lambda_sites > 0 {
        diagnostics.push(diagnostic(
            "jre_lambda_sites",
            DiagnosticSeverity::Info,
            &format!(
                "{lambda_sites} dynamic site(s) read under {}: {} presented, {} refused",
                LAMBDA.rule(),
                program.lambdas_presented,
                program.lambda_refusals.len(),
            ),
        ));
    }
    // The three shapes of 2.2 report the same way: every refusal is a diagnostic of its own, and a
    // summary states how many candidates were read and how many were presented. A run that read no
    // candidate of a shape says nothing about that shape's rule at all.
    for gap in chains.refusals() {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    let (concat_read, concat_presented) = chains.counts();
    if concat_read > 0 {
        diagnostics.push(diagnostic(
            "jre_concat_chains",
            DiagnosticSeverity::Info,
            &format!(
                "{concat_read} concatenation candidate(s) read under {}: {concat_presented} presented, {} refused",
                CONCAT.rule(),
                concat_read - concat_presented,
            ),
        ));
    }
    for gap in &program.accessor_refusals {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    let accessor_sites = program.accessors_presented + count_of(program.accessor_refusals.len());
    if accessor_sites > 0 {
        diagnostics.push(diagnostic(
            "jre_accessor_sites",
            DiagnosticSeverity::Info,
            &format!(
                "{accessor_sites} accessor call site(s) read under {}: {} presented as a field access, {} refused",
                ACCESSOR.rule(),
                program.accessors_presented,
                program.accessor_refusals.len(),
            ),
        ));
    }
    if let Some(gap) = bridge.as_ref().and_then(|plan| plan.refusal()) {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    if let Some(plan) = bridge.as_ref() {
        diagnostics.push(diagnostic(
            "jre_bridge",
            DiagnosticSeverity::Info,
            &format!(
                "the body was read under {}: {}",
                BRIDGE.rule(),
                if plan.presented() {
                    "presented as the forward it is"
                } else {
                    "not presented as a forward"
                }
            ),
        ));
    }
    // P3 2.3's four shapes report the same way the three of 2.2 do: every refusal is a diagnostic of
    // its own, and a summary states how many candidates were read and how many were presented. A body
    // that read none of a shape says nothing about that shape's rule at all — except for the
    // declaration, which every body has and which therefore always states what it read.
    for gap in sites.refusals(&committed_presentations) {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    let (new_read, new_presented) = sites.counts(&committed_presentations);
    if new_read > 0 {
        diagnostics.push(diagnostic(
            "jre_new_sites",
            DiagnosticSeverity::Info,
            &format!(
                "{new_read} construction candidate(s) read under {}: {new_presented} presented as `new`, {} refused",
                NEW.rule(),
                new_read - new_presented,
            ),
        ));
    }
    for gap in fields.refusals(committed_presentations.field_positions()) {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    let (field_read, field_presented) = fields.counts(committed_presentations.field_positions());
    if field_read > 0 {
        diagnostics.push(diagnostic(
            "jre_field_accesses",
            DiagnosticSeverity::Info,
            &format!(
                "{field_read} field instruction(s) read under {}: {field_presented} presented, {} refused",
                FIELD.rule(),
                field_read - field_presented,
            ),
        ));
    }
    for gap in enums.refusals() {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    }
    let (enum_read, enum_presented) = enums.counts();
    if enum_read > 0 {
        // The boundary is stated where the shape is: the read is the bytecode's own dispatch, and the
        // mapping from its entries to enum constants is a class-level fact of *another* class this
        // run never read (P3 2.3).
        diagnostics.push(diagnostic(
            "jre_enumswitch",
            DiagnosticSeverity::Info,
            &format!(
                "{enum_read} dispatch-table read(s) read under {}: {enum_presented} presented as the table read the bytecode performs, {} refused; the constants those entries stand for are the enum class's own declaration, which this run does not hold, so no `case T.CONST:` label is written",
                ENUMSWITCH.rule(),
                enum_read - enum_presented,
            ),
        ));
    }
    if let Some(gap) = prologues.refusal() {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    } else if let Some(prologue) = prologues.prologue() {
        diagnostics.push(diagnostic(
            "jre_constructor_prologue",
            DiagnosticSeverity::Info,
            &format!(
                "the body is an instance initializer and its prologue is written under {} as `{}`: the call at BCI {} names `{}`, and the class that declares this constructor is `{}`",
                INIT.rule(),
                prologue.target.spell(),
                prologue.bci,
                prologue.class,
                prologue.declared,
            ),
        ));
    }
    if let Some(gap) = declaration.refusal() {
        diagnostics.push(diagnostic(
            gap.code(),
            DiagnosticSeverity::Warning,
            gap.message(),
        ));
    } else if let Some(declared) = declaration.declaration() {
        diagnostics.push(diagnostic(
            "jre_declaration",
            DiagnosticSeverity::Info,
            &format!(
                "the artifact's envelope states the member's declaration under {}: {}",
                DECLARATION.rule(),
                declared.form.spell()
            ),
        ));
    }
    // ---------------------------------------------------------------------------------------
    // The exact source is committed. Only the read-owning adapter can compare its binding before
    // optional publication; a public Java request supplies assertions and cannot acquire that
    // authority by constructing a subject or matching a method-site shape.
    // A supplied subject is a caller label, not proof that this entry read a physical method.
    // The read-owning adapter compares its own binding here, before optional materialization,
    // and attaches that metadata to its selected-read result after we return.
    let publish = match gate.as_mut() {
        Some(gate) => gate(
            &emitted.text,
            artifact_configuration.expect("a publication gate computed semantic inputs"),
        ),
        None => true,
    };
    let artifact = RecoveryArtifact::unbound(selection.expected_artifact());
    if let (Some(refusal), Some(code)) =
        (artifact.agreement().refusal(), artifact.agreement().code())
    {
        // The verdict is a gap of this run, stated in the vocabulary every other gap uses. It is a
        // warning and not a stop: the artifact was committed and is delivered, and what the verdict
        // refuses is the attachment of this run's evidence to another artifact.
        diagnostics.push(diagnostic(code, DiagnosticSeverity::Warning, refusal));
    }
    let projection_proof = if needs_projection_proof {
        let allocations = match sites.projection_records(
            &committed_presentations,
            request.member_inner_targets,
            budget,
        ) {
            Ok(records) => records,
            Err(stop) => {
                return stopped(
                    method,
                    profile,
                    runtime_profile.clone(),
                    &selection,
                    stop,
                    budget,
                );
            }
        };
        Some(ProjectionProof {
            origins: std::mem::take(&mut emitted.projection_origins),
            has_own_origin: emitted.has_own_origin,
            allocations,
            declaration_presented: declaration.declaration().is_some(),
            structured_regions: structured
                && (!recovered.regions.is_empty() || dead_loop_handler.is_some()),
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
        })
    } else {
        None
    };
    let attaches = artifact.attaches() && publish;
    // ---------------------------------------------------------------------------------------
    // The evidence phase: the artifact is committed and every diagnostic of this run is stated, and
    // what the request selected is materialized now — one owning record at a time, within the same
    // budget, in the fixed order this layer states its categories in.
    //
    // Every category is materialized *after* this line, including the rule records and the segment
    // table: the rules decided before the artifact was written, but their owning records are written
    // from the plans here. A refusal in the phase therefore stops the *materialization* and nothing
    // else — the text, its planes and the gaps above stay exactly what this run produced, the
    // category in flight reports the prefix it delivered, the categories the phase never reached
    // stay `NotPerformed`, and the run's execution states the real stop.
    // ---------------------------------------------------------------------------------------
    let publication = Publication::of(&selection);
    let mut evidence = RecoveryEvidence::pending(&selection);
    let mut phase = EvidencePhase::new();
    let range = selection.driver_bci_range();

    // The region records: the run holds every region either way, and the records are built here —
    // one by one, each after the charge that pays for it — only for the regions the selected driver
    // range intersects. A region is kept or dropped as a unit, with the origins it states for
    // itself.
    let (regions, reached) = if attaches && selection.requests(RecoveryEvidenceKind::RegionDetails)
    {
        phase.materialize(
            budget,
            recovered.regions.iter().map(RegionRecordSource::Region)
                .chain(dead_loop_handler.iter().map(RegionRecordSource::DeadLoopHandler))
                .filter(|source| match source {
                    RegionRecordSource::Region(region) => in_driver_range(region, range),
                    RegionRecordSource::DeadLoopHandler(proof) => range.is_none_or(|range| range.intersects_any([proof.handler.bci()])),
                }),
            |source| match source {
                RegionRecordSource::Region(region) => region_record(region),
                RegionRecordSource::DeadLoopHandler(proof) => {
                    crate::demand_counts::record_built(RecoveryEvidenceKind::RegionDetails);
                    RegionRecord {
                        bci: proof.handler.bci(),
                        structured: true,
                        blocks: vec![proof.handler.bci()],
                        code: None,
                        message: Some("the fixed loop-transfer catch-all has no throwable protected instruction; its physical handler is accounted for by the loop certificate".to_owned()),
                        rule: Some(crate::pass::FINALLY.rule()),
                    }
                }
            },
        )
    } else {
        (Vec::new(), Materialized::None)
    };
    evidence.materialized(RecoveryEvidenceKind::RegionDetails, reached);

    // Every rule record of the run, in the order this layer reads the rules. One category, nine
    // plans: the category is complete only when every one of its records was materialized, and the
    // phase's own stop ends it wherever it lands.
    let mut lambdas: Vec<LambdaRecord> = Vec::new();
    let mut concats: Vec<ConcatRecord> = Vec::new();
    let mut accessors: Vec<AccessorRecord> = Vec::new();
    let mut bridges: Vec<BridgeRecord> = Vec::new();
    let mut news: Vec<NewRecord> = Vec::new();
    let mut field_records: Vec<FieldRecord> = Vec::new();
    let mut enum_switches: Vec<EnumSwitchRecord> = Vec::new();
    let mut init: Option<InitRecord> = None;
    let mut declaration_record: Option<DeclarationRecord> = None;
    if attaches && selection.requests(RecoveryEvidenceKind::RuleDetails) {
        let mut delivery = Delivery::new(&phase);
        lambdas = delivery.take(program.materialize_lambdas(publication, &mut phase, budget));
        concats = delivery.take(chains.materialize(publication, &mut phase, budget));
        accessors = delivery.take(program.materialize_accessors(publication, &mut phase, budget));
        bridges = match bridge.as_ref() {
            Some(plan) => delivery
                .take_one(plan.materialize(publication, &mut phase, budget))
                .into_iter()
                .collect(),
            None => Vec::new(),
        };
        news = delivery.take(sites.materialize(
            &committed_presentations,
            publication,
            &mut phase,
            budget,
        ));
        field_records = delivery.take(fields.materialize(
            committed_presentations.field_positions(),
            publication,
            &mut phase,
            budget,
        ));
        enum_switches = delivery.take(enums.materialize(publication, &mut phase, budget));
        init = prologues
            .answered()
            .then(|| delivery.take_one(prologues.materialize(publication, &mut phase, budget)))
            .flatten();
        declaration_record =
            delivery.take_one(declaration.materialize(publication, &mut phase, budget));
        evidence.materialized(RecoveryEvidenceKind::RuleDetails, delivery.reached());
    }

    // The names the presentation had to replace: per local slot rather than per bytecode index, so a
    // driver range neither selects nor drops one of them — a request that selects this category over
    // a range gets it whole.
    let (aliased_names, reached) =
        if attaches && selection.requests(RecoveryEvidenceKind::NameDetails) {
            phase.materialize(
                budget,
                names.names().filter(|name| name.aliased().is_some()),
                aliased_name,
            )
        } else {
            (Vec::new(), Materialized::None)
        };
    evidence.materialized(RecoveryEvidenceKind::NameDetails, reached);

    // Replay the decided AST and verify every byte against the committed artifact.
    let mut gate_stop: Option<StopReason> = None;
    let (source_map, reached) = if attaches && selection.requests(RecoveryEvidenceKind::SourceMap) {
        match emit_source_map(
            &program.stmts,
            request.facts,
            declaration.declaration(),
            member,
            SegmentPublication::of(&selection),
            &emitted,
            request.declared_types_cause,
            &mut phase,
            budget,
        ) {
            Ok((map, reached)) => (map, reached),
            Err(stop) => {
                gate_stop = Some(stop);
                (SourceMap::default(), Materialized::None)
            }
        }
    } else {
        (SourceMap::default(), Materialized::None)
    };
    if gate_stop.is_none() {
        evidence.materialized(RecoveryEvidenceKind::SourceMap, reached);
    }

    // Gather observations from the decided plans only when every earlier category had its turn.
    let (proof_obligations, reached) = if attaches
        && selection.requests(RecoveryEvidenceKind::ProofObligations)
        && !phase.stopped()
        && gate_stop.is_none()
    {
        let mut drafts: Vec<ProofObligationDraft> = Vec::new();
        for site in &program.lambdas {
            let mut positions = vec![site.use_site];
            positions.extend(site.captures.iter().filter_map(|capture| capture.bci));
            if let Some(refusal) = &site.refusal {
                drafts.push(ProofObligationDraft::unproved(
                    crate::lambda::RULE,
                    Some(site.use_site),
                    positions,
                    refusal.code,
                    refusal.message.clone(),
                ));
            } else {
                drafts.push(ProofObligationDraft::proved(
                    crate::lambda::RULE,
                    Some(site.use_site),
                    positions,
                    match site.form {
                        Some(crate::lambda::LambdaForm::MethodReference) => {
                            "verified dynamic site presented as method reference"
                        }
                        _ => "verified dynamic site presented as lambda",
                    },
                ));
            }
        }
        drafts.extend(chains.proof_obligations());
        for site in &program.accessors {
            if let Some(refusal) = &site.refusal {
                drafts.push(ProofObligationDraft::unproved(
                    crate::accessor::RULE,
                    Some(site.call_site),
                    vec![site.call_site],
                    refusal.code,
                    refusal.message.clone(),
                ));
            } else if site.presented {
                drafts.push(ProofObligationDraft::proved(
                    crate::accessor::RULE,
                    Some(site.call_site),
                    vec![site.call_site],
                    format!("verified synthetic accessor at BCI {}", site.call_site),
                ));
            }
        }
        if let Some(plan) = bridge.as_ref() {
            drafts.push(plan.proof_obligation());
        }
        drafts.extend(sites.proof_obligations(&committed_presentations));
        drafts.extend(fields.proof_obligations(committed_presentations.field_positions()));
        drafts.extend(enums.proof_obligations());
        if let Some(draft) = prologues.proof_obligation() {
            drafts.push(draft);
        }
        if let Some(draft) = declaration.proof_obligation() {
            drafts.push(draft);
        }
        if let Some(proof) = dead_loop_handler.as_ref() {
            drafts.push(ProofObligationDraft::proved(
                crate::pass::FINALLY.rule(),
                Some(proof.handler.bci()),
                vec![proof.handler.bci()],
                "verified loop-transfer catch-all with no throwable protected instruction",
            ));
        }
        drafts.extend(type_switch_obligation(&program));
        // Only a fallback whose own `pass` names a rule. The reason's `at` (and its
        // `block_bci`, when it has one) is the anchor; an ancestor region contributes neither
        // its rule nor its blocks. Ownerless walk fallbacks stay in the text, RegionDetails,
        // and the diagnostics above, and do not format an obligation.
        for reason in &region_fallbacks {
            let Some((pass, at, block_bci)) = reason.refusal_site() else {
                continue;
            };
            let mut positions = vec![at];
            if let Some(block_bci) = block_bci {
                positions.push(block_bci);
            }
            drafts.push(ProofObligationDraft::unproved(
                pass.rule(),
                Some(at),
                positions,
                reason.code(),
                reason.message(),
            ));
        }
        drafts.sort_by_key(ProofObligationDraft::sort_key);
        phase.materialize(
            budget,
            drafts
                .into_iter()
                .filter(|draft| draft.matches_range(range)),
            |draft| draft.into_record(member),
        )
    } else {
        (Vec::new(), Materialized::None)
    };
    evidence.materialized(RecoveryEvidenceKind::ProofObligations, reached);

    // The stop of the evidence phase, when it stopped — and the one the source-map gate states when
    // the replayed writes disagreed with the committed artifact: both are stated in the same
    // vocabulary every other stop of this layer uses, and neither is a claim about the artifact.
    let stop = gate_stop.or_else(|| phase.stopped().then(|| phase.reason()));
    let execution = match &stop {
        Some(reason) => {
            diagnostics.push(stop_diagnostic(reason));
            stop_execution(reason, budget.usage())
        }
        None => ExecutionReport::Complete {
            usage: budget.usage(),
        },
    };
    let report = RecoveryReport {
        input_origin: RecoveryInputOrigin::CallerSupplied,
        source_target: request.source_target,
        runtime_profile: request.runtime_profile.clone(),
        representation: if structured {
            Representation::Java
        } else {
            Representation::Mixed
        },
        quality: if structured {
            Quality::Structured
        } else {
            Quality::Fallback
        },
        syntax_status: if !structured || names.any_aliased() {
            SyntaxStatus::NotJava
        } else {
            SyntaxStatus::Unchecked
        },
        compile_status: CompileStatus::NotAttempted,
        semantic_validation: SemanticValidation::Unproven,
        verification: VerificationStatus::NotPerformed,
        execution,
        outcome: RecoveryOutcome::Produced,
        content,
        text: emitted.text,
        source_map,
        projection_proof,
        regions,
        lambdas,
        concats,
        accessors,
        bridges,
        news,
        fields: field_records,
        enum_switches,
        init,
        declaration: declaration_record,
        fallbacks,
        aliased_names,
        proof_obligations,
        parameter_names: (0..request.facts.method().parameters())
            .map(|slot| {
                parameter_types
                    .contains_key(&slot)
                    .then(|| names.whole(slot).map(|name| name.text().to_owned()))
                    .flatten()
            })
            .collect(),
        diagnostics,
        method,
        rules,
        evidence,
        artifact,
    };
    debug_assert!(
        report.evidence.agrees_with(&report),
        "the evidence status list disagrees with the payload it describes"
    );
    report
}

/// The only caller AST shape this class-source slice retains: a sole direct `return new T()`.
/// Counts retained statements, expressions, and class-source side tables before cloning a full
/// selected child AST. The iterative walk bounds stack use independently of source nesting depth.
/// A conservative lexical demand filter only. A hit retains the emitting node's real origins;
/// later projection proofs still verify exact tokens and physical CP/SSA facts. No hit proves a
/// class relation. Ordinary recovery never constructs this list or retains the index.
fn projection_needles(
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
) -> Result<Vec<String>, StopReason> {
    let mut names = Vec::new();
    let raw = request.projection_types.iter().copied().chain(
        request
            .member_inner_targets
            .iter()
            .flat_map(|target| [target.owner.0.as_slice(), target.outer.0.as_slice()]),
    );
    for name in raw {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            name.len() as u64,
            None,
        )?;
        let Some(name) = jarde_reader::model::decode_mutf8_cow(name) else {
            continue;
        };
        let Some(leaf) = name
            .rsplit(['/', '$'])
            .next()
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1 + leaf.len() as u64,
            None,
        )?;
        names.push(leaf.to_owned());
    }
    // Capture stores can be removed only at their own exact statement origin. Their names come
    // from the selected class's already supplied synthetic field declarations, never from a guess.
    for field in request.ir.class_fields().unwrap_or(&[]) {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::AnalysisSteps,
            1,
            None,
        )?;
        if field.access_flags & 0x1000 == 0 {
            continue;
        }
        let Some(name) = jarde_reader::model::decode_mutf8_cow(&field.name.raw().0) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1 + name.len() as u64,
            None,
        )?;
        names.push(name.into_owned());
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn program_node_count(program: &build::Program) -> u64 {
    let mut count = u64::try_from(program.statements).unwrap_or(u64::MAX);
    count = count
        .saturating_add(u64::try_from(program.field_increments.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(program.lambdas.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(program.accessors.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(program.array_constructor_sites.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(program.lambda_refusals.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(program.accessor_refusals.len()).unwrap_or(u64::MAX));
    let mut statements: Vec<_> = program.stmts.iter().collect();
    let mut expressions = Vec::<&Expr>::new();
    while let Some(statement) = statements.pop() {
        use StmtKind as K;
        match &statement.kind {
            K::Declare { value, .. } => expressions.extend(value.iter()),
            K::Assign { value, .. } | K::Expr(value) | K::Throw { value } => {
                expressions.push(value)
            }
            K::Assert { cond, message } => {
                expressions.push(cond);
                expressions.extend(message.iter());
            }
            K::FieldAssign {
                receiver, value, ..
            } => {
                expressions.extend(receiver.iter());
                expressions.push(value);
            }
            K::IndexAssign {
                array,
                index,
                value,
                ..
            } => {
                expressions.extend([array, index, value]);
            }
            K::ConstructorCall { args, .. } => expressions.extend(args),
            K::Return { value } => expressions.extend(value.iter()),
            K::If {
                cond,
                then_body,
                else_body,
            } => {
                expressions.push(cond);
                statements.extend(then_body);
                statements.extend(else_body);
            }
            K::While { cond, body, .. } | K::DoWhile { cond, body, .. } => {
                expressions.push(cond);
                statements.extend(body);
            }
            K::For {
                init,
                cond,
                update,
                body,
                ..
            } => {
                statements.extend([init.as_ref(), update.as_ref()]);
                expressions.push(cond);
                statements.extend(body);
            }
            K::ForEach { iterable, body, .. } => {
                expressions.push(iterable);
                statements.extend(body);
            }
            K::Switch { value, arms } => {
                expressions.push(value);
                for arm in arms {
                    statements.extend(&arm.body);
                }
            }
            K::Try {
                resources,
                catches,
                body,
                finally_body,
            } => {
                expressions.extend(resources.iter().map(|resource| &resource.value));
                for catch in catches {
                    statements.extend(&catch.body);
                }
                statements.extend(body);
                statements.extend(finally_body.iter().flatten());
            }
            K::Synchronized { lock, body } => {
                expressions.push(lock);
                statements.extend(body);
            }
            K::Break { .. } | K::Continue { .. } | K::Fallback { .. } => {}
        }
    }
    while let Some(expression) = expressions.pop() {
        count = count.saturating_add(1);
        use ExprKind as K;
        match &expression.kind {
            K::ArrayAssign { target, value, .. } => {
                expressions.extend([target.as_ref(), value.as_ref()]);
            }
            K::LocalAssign { value, .. }
            | K::InstanceOf { value, .. }
            | K::PostfixUpdate { target: value, .. }
            | K::PrefixUpdate { target: value, .. }
            | K::ArrayLength { array: value }
            | K::Cast { value, .. }
            | K::Not { value }
            | K::Neg { value } => expressions.push(value),
            K::Call { receiver, args, .. } => {
                expressions.extend(receiver.iter().map(Box::as_ref));
                expressions.extend(args);
            }
            K::New {
                qualifier, args, ..
            } => {
                expressions.extend(qualifier.iter().map(Box::as_ref));
                expressions.extend(args);
            }
            K::Lambda {
                body: crate::ast::LambdaBody::Expression(body),
                ..
            }
            | K::MethodReference {
                qualifier: body, ..
            } => {
                expressions.push(body);
            }
            K::Lambda {
                body: crate::ast::LambdaBody::Block(stmts),
                ..
            } => statements.extend(stmts),
            K::Field { receiver, .. } => expressions.push(receiver),
            K::Index { array, index } => expressions.extend([array.as_ref(), index.as_ref()]),
            K::NewArray {
                lengths,
                initializers,
                ..
            } => {
                expressions.extend(lengths);
                expressions.extend(initializers.iter().flatten());
            }
            K::Binary { left, right, .. } => {
                expressions.extend([left.as_ref(), right.as_ref()]);
            }
            K::Conditional {
                test,
                when_true,
                when_false,
            } => {
                expressions.extend([test.as_ref(), when_true.as_ref(), when_false.as_ref()]);
            }
            K::IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                expressions.push(selector);
                expressions.extend(arms.iter().map(|arm| &arm.value));
                expressions.push(default);
            }
            K::TypeSwitch {
                selector,
                arms,
                default,
            } => {
                expressions.push(selector);
                expressions.extend(arms.iter().flat_map(|arm| arm.expressions()));
                if let Some(default) = default {
                    expressions.push(default);
                }
            }
            K::Concat { parts } => expressions.extend(parts.iter().map(|part| &part.value)),
            K::Local(_)
            | K::Integer(_)
            | K::IntegerConstantName { .. }
            | K::Boolean(_)
            | K::Long(_)
            | K::Float(_)
            | K::Double(_)
            | K::Str(_)
            | K::Null
            | K::ClassLiteral { .. }
            | K::Path(_)
            | K::QualifiedThis { .. }
            | K::Super { .. } => {}
        }
    }
    count.max(1)
}

fn class_source_direct_return_new(program: &build::Program) -> Option<(Vec<u32>, &str, &[Expr])> {
    // The method returns one anonymous allocation directly. A prologue of local declarations may
    // precede the return — javac still evaluates every statement in order, and the projected
    // `new Super(args) { ... }` replays them unchanged — but no other statement shape: the
    // retained body is exactly local declarations and the one return.
    if program.ragged || program.statements != program.stmts.len() {
        return None;
    }
    let (last, leading) = program.stmts.split_last()?;
    if !leading
        .iter()
        .all(|statement| matches!(statement.kind, StmtKind::Declare { .. }))
    {
        return None;
    }
    let StmtKind::Return {
        value: Some(expression),
    } = &last.kind
    else {
        return None;
    };
    let ExprKind::New {
        ty,
        qualifier: None,
        member_name: None,
        args,
        ..
    } = &expression.kind
    else {
        return None;
    };
    let primary = expression.origin.primary().bci();
    let mut bcis = vec![primary];
    bcis.extend(
        expression
            .origin
            .derived()
            .iter()
            .map(|origin| origin.bci())
            .filter(|bci| *bci != primary),
    );
    Some((bcis, ty.as_str(), args))
}

/// One local-declaration statement whose sole initializer is an anonymous allocation. The target
/// must spell pool-form (`$` in its binary name): this shape serves the anonymous projection, and
/// an ordinary nameable class's allocation (`Inner inner = new Inner();`) is not an anonymous
/// site — counting one would consume the proved-site count and suppress an unrelated anonymous
/// projection in the same class.
fn class_source_local_decl_initializer_new(
    statement: &crate::ast::Stmt,
) -> Option<(Vec<u32>, &str, &[Expr])> {
    let StmtKind::Declare {
        value: Some(expression),
        ..
    } = &statement.kind
    else {
        return None;
    };
    // The declared initializer is exactly the allocation, and the same expression shape the
    // direct-return scan takes: one `new Child(args)` with no qualifier, no explicit constructor
    // body reference and no diamond. The expression-level match is the shared scan's core; only
    // the statement position differs (design criterion 5: the shape is stated by where the
    // statement sits).
    let ExprKind::New {
        ty,
        qualifier: None,
        member_name: None,
        args,
        ..
    } = &expression.kind
    else {
        return None;
    };
    if !ty.contains('$') {
        return None;
    }
    let primary = expression.origin.primary().bci();
    let mut bcis = vec![primary];
    bcis.extend(
        expression
            .origin
            .derived()
            .iter()
            .map(|origin| origin.bci())
            .filter(|bci| *bci != primary),
    );
    Some((bcis, ty.as_str(), args))
}

/// The proved anonymous allocation site of one retained method body, over both shapes the
/// superclass projection consumes. A direct-return match always wins, so every body the
/// pre-relaxation scan accepted produces the same site with the same shape; the local-declaration
/// initializer shape is only derived when no direct return matches, and then only when the body
/// holds exactly one such declaration (two or more initializer sites leave the method without a
/// proved site — design criterion 2 keeps the proved-allocation count at one).
pub(crate) fn class_source_anonymous_site(
    program: &build::Program,
) -> Option<(Vec<u32>, &str, &[Expr], AnonymousSiteShape)> {
    if program.ragged || program.statements != program.stmts.len() {
        return None;
    }
    if let Some((bcis, ty, args)) = class_source_direct_return_new(program) {
        return Some((bcis, ty, args, AnonymousSiteShape::DirectReturn));
    }
    let mut candidates = program
        .stmts
        .iter()
        .filter_map(class_source_local_decl_initializer_new);
    let (bcis, ty, args) = match (candidates.next(), candidates.next()) {
        (Some(site), None) => site,
        _ => return None,
    };
    Some((bcis, ty, args, AnonymousSiteShape::LocalDeclInitializer))
}

/// Captures the class initializer's already-built top-level statements and the field identities
/// proved by this same recovery's `field@1` plan. The returned candidates are an adapter handoff,
/// never a second artifact or a projection decision.
fn class_initializer_candidates(
    request: &RecoveryRequest<'_>,
    program: &build::Program,
    fields: &field::Plan,
    budget: &mut Budget,
) -> Result<ClassInitializerCandidates, StopReason> {
    crate::stop::poll(budget, None)?;
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        None,
    )?;
    let member = request
        .ir
        .declaration()
        .map(|declaration| declaration.identity().clone());
    let has_exception_handlers = request
        .ir
        .code()
        .is_none_or(|code| code.exception_handler_count != 0 || code.stopped_at.is_some());
    let mut steps = Vec::new();
    for (order, statement) in program.stmts.iter().enumerate() {
        let bci = statement.origin.primary().bci();
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            1,
            Some(bci),
        )?;
        crate::stop::poll(budget, Some(bci))?;
        let step = match &statement.kind {
            crate::ast::StmtKind::FieldAssign {
                receiver,
                name: spelled_name,
                op,
                value,
            } => match fields.claim(bci) {
                Some((evidence, shape))
                    if evidence.access == FieldAccess::Write && shape.writes() =>
                {
                    charge_expression_tree(value, budget)?;
                    let field_reads = class_initializer_field_reads(value, fields, budget)?;
                    let source_items = u64::try_from(statement.origin.derived().len())
                        .unwrap_or(u64::MAX)
                        .saturating_add(1);
                    crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::IrItems,
                        source_items.saturating_add(4),
                        Some(bci),
                    )?;
                    crate::stop::poll(budget, Some(bci))?;
                    ClassInitializerStep::FieldWrite(Box::new(ClassInitializerFieldWrite {
                        order,
                        bci: evidence.bci,
                        owner: evidence.owner.clone(),
                        name: evidence.name.clone(),
                        spelled_name: spelled_name.clone(),
                        descriptor: evidence.descriptor.clone(),
                        is_static: evidence.is_static,
                        has_receiver: receiver.is_some(),
                        op: *op,
                        source: statement.origin.clone(),
                        value: value.clone(),
                        field_reads,
                    }))
                }
                _ => ClassInitializerStep::Other {
                    order,
                    bci,
                    kind: ClassInitializerStatementKind::UnattributedFieldWrite,
                },
            },
            kind => ClassInitializerStep::Other {
                order,
                bci,
                kind: class_initializer_statement_kind(kind),
            },
        };
        steps.push(step);
    }
    let enum_statements = if request
        .facts
        .method()
        .declaring_class()
        .is_some_and(|class| class.access_flags() & ACC_ENUM != 0)
    {
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(program.statements).unwrap_or(u64::MAX),
            None,
        )?;
        crate::stop::poll(budget, None)?;
        program.stmts.clone()
    } else {
        Vec::new()
    };
    Ok(ClassInitializerCandidates {
        member,
        has_exception_handlers,
        steps,
        statements: enum_statements,
        #[cfg(any(test, feature = "test-support"))]
        observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
    })
}

/// Retains the small top-level AST shapes needed by the bounded enum constructor proof.
fn class_enum_constructor_candidates(
    request: &RecoveryRequest<'_>,
    program: &build::Program,
    fields: &field::Plan,
    code: &jarde_reader::classfile::MethodCodeFacts,
    budget: &mut Budget,
) -> Result<ClassEnumConstructorCandidates, StopReason> {
    crate::stop::poll(budget, None)?;
    let member = request
        .ir
        .declaration()
        .map(|declaration| declaration.identity().clone());
    let has_exception_handlers = code.exception_handler_count != 0
        || code.exception_handler_count as usize != code.exception_handlers.len()
        || code.stopped_at.is_some();
    let mut steps = Vec::with_capacity(program.stmts.len());
    for (order, statement) in program.stmts.iter().enumerate() {
        let bci = statement.origin.primary().bci();
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            u64::try_from(statement.origin.derived().len())
                .unwrap_or(u64::MAX)
                .saturating_add(1),
            Some(bci),
        )?;
        crate::stop::poll(budget, Some(bci))?;
        let kind = match &statement.kind {
            StmtKind::ConstructorCall { target, args } => {
                for argument in args {
                    charge_expression_tree(argument, budget)?;
                }
                ClassEnumConstructorStepKind::ConstructorCall {
                    target: *target,
                    args: args.clone(),
                }
            }
            StmtKind::Expr(expression) => {
                charge_expression_tree(expression, budget)?;
                ClassEnumConstructorStepKind::Expression(expression.clone())
            }
            StmtKind::FieldAssign {
                receiver,
                name,
                op,
                value,
            } => {
                if let Some(receiver) = receiver {
                    charge_expression_tree(receiver, budget)?;
                }
                charge_expression_tree(value, budget)?;
                crate::stop::charge(
                    budget,
                    jarde_reader::budget::CountedBudgetDimension::IrItems,
                    1,
                    Some(bci),
                )?;
                let field = fields.claim(bci).and_then(|(evidence, shape)| {
                    (evidence.access == FieldAccess::Write && shape.writes()).then(|| {
                        ClassEnumConstructorField {
                            bci: evidence.bci,
                            owner: evidence.owner.clone(),
                            name: evidence.name.clone(),
                            descriptor: evidence.descriptor.clone(),
                            is_static: evidence.is_static,
                        }
                    })
                });
                ClassEnumConstructorStepKind::FieldWrite {
                    field,
                    spelled_name: name.clone(),
                    receiver: receiver.clone(),
                    op: *op,
                    value: Box::new(value.clone()),
                }
            }
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    charge_expression_tree(value, budget)?;
                }
                ClassEnumConstructorStepKind::Return {
                    value: value.clone(),
                }
            }
            other => ClassEnumConstructorStepKind::Other(class_initializer_statement_kind(other)),
        };
        steps.push(ClassEnumConstructorStep {
            order,
            bci,
            source: statement.origin.clone(),
            kind,
        });
    }
    let complete = !program.ragged
        && program.statements == program.stmts.len()
        && code.stopped_at.is_none()
        && matches!(code.execution, ExecutionReport::Complete { .. })
        && code.exception_handler_count as usize == code.exception_handlers.len()
        && code.instructions.len() == code.operands().len();
    Ok(ClassEnumConstructorCandidates {
        member,
        complete,
        has_exception_handlers,
        steps,
        #[cfg(any(test, feature = "test-support"))]
        observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
    })
}

/// Retains every field-shaped RHS node only when the same method's field plan proves its identity.
fn class_initializer_field_reads(
    expression: &crate::ast::Expr,
    fields: &field::Plan,
    budget: &mut Budget,
) -> Result<Option<Vec<ClassInitializerFieldRead>>, StopReason> {
    let mut reads = Vec::new();
    let mut complete = true;
    visit_class_initializer_field_reads(expression, fields, budget, &mut reads, &mut complete)?;
    Ok(complete.then_some(reads))
}

fn visit_class_initializer_field_reads(
    expression: &crate::ast::Expr,
    fields: &field::Plan,
    budget: &mut Budget,
    reads: &mut Vec<ClassInitializerFieldRead>,
    complete: &mut bool,
) -> Result<(), StopReason> {
    use crate::ast::ExprKind;

    match &expression.kind {
        ExprKind::Field { receiver, .. } => {
            let bci = expression.origin.primary().bci();
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(bci),
            )?;
            crate::stop::poll(budget, Some(bci))?;
            match fields.claim(bci) {
                Some((evidence, shape))
                    if evidence.access == FieldAccess::Read && !shape.writes() =>
                {
                    reads.push(ClassInitializerFieldRead {
                        bci: evidence.bci,
                        owner: evidence.owner.clone(),
                        name: evidence.name.clone(),
                        descriptor: evidence.descriptor.clone(),
                        is_static: evidence.is_static,
                    });
                }
                _ => *complete = false,
            }
            visit_class_initializer_field_reads(receiver, fields, budget, reads, complete)?;
        }
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                visit_class_initializer_field_reads(receiver, fields, budget, reads, complete)?;
            }
            for arg in args {
                visit_class_initializer_field_reads(arg, fields, budget, reads, complete)?;
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                visit_class_initializer_field_reads(qualifier, fields, budget, reads, complete)?;
            }
            for arg in args {
                visit_class_initializer_field_reads(arg, fields, budget, reads, complete)?;
            }
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Expression(body),
            ..
        } => {
            visit_class_initializer_field_reads(body, fields, budget, reads, complete)?;
        }
        ExprKind::Lambda {
            body: crate::ast::LambdaBody::Block(stmts),
            ..
        } => for_each_statement_parts(stmts, &mut |part| {
            if let StatementPart::Expression(expression) = part {
                visit_class_initializer_field_reads(expression, fields, budget, reads, complete)?;
            }
            Ok(())
        })?,
        ExprKind::LocalAssign {
            value: qualifier, ..
        }
        | ExprKind::MethodReference { qualifier, .. }
        | ExprKind::ArrayLength { array: qualifier }
        | ExprKind::Cast {
            value: qualifier, ..
        }
        | ExprKind::InstanceOf {
            value: qualifier, ..
        }
        | ExprKind::Not { value: qualifier }
        | ExprKind::Neg { value: qualifier }
        | ExprKind::PostfixUpdate {
            target: qualifier, ..
        } => {
            visit_class_initializer_field_reads(qualifier, fields, budget, reads, complete)?;
        }
        ExprKind::PrefixUpdate { target, .. } => {
            *complete = false;
            visit_class_initializer_field_reads(target, fields, budget, reads, complete)?;
        }
        ExprKind::ArrayAssign { target, value, .. } => {
            *complete = false;
            visit_class_initializer_field_reads(target, fields, budget, reads, complete)?;
            visit_class_initializer_field_reads(value, fields, budget, reads, complete)?;
        }
        ExprKind::Index { array, index } => {
            visit_class_initializer_field_reads(array, fields, budget, reads, complete)?;
            visit_class_initializer_field_reads(index, fields, budget, reads, complete)?;
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for length in lengths {
                visit_class_initializer_field_reads(length, fields, budget, reads, complete)?;
            }
            if let Some(initializers) = initializers {
                for value in initializers {
                    visit_class_initializer_field_reads(value, fields, budget, reads, complete)?;
                }
            }
        }
        ExprKind::Binary { left, right, .. } => {
            visit_class_initializer_field_reads(left, fields, budget, reads, complete)?;
            visit_class_initializer_field_reads(right, fields, budget, reads, complete)?;
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            visit_class_initializer_field_reads(test, fields, budget, reads, complete)?;
            visit_class_initializer_field_reads(when_true, fields, budget, reads, complete)?;
            visit_class_initializer_field_reads(when_false, fields, budget, reads, complete)?;
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            visit_class_initializer_field_reads(selector, fields, budget, reads, complete)?;
            for arm in arms {
                visit_class_initializer_field_reads(&arm.value, fields, budget, reads, complete)?;
            }
            visit_class_initializer_field_reads(default, fields, budget, reads, complete)?;
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            visit_class_initializer_field_reads(selector, fields, budget, reads, complete)?;
            for expression in arms.iter().flat_map(|arm| arm.expressions()) {
                visit_class_initializer_field_reads(expression, fields, budget, reads, complete)?;
            }
            if let Some(default) = default {
                visit_class_initializer_field_reads(default, fields, budget, reads, complete)?;
            }
        }
        ExprKind::Concat { parts } => {
            for part in parts {
                visit_class_initializer_field_reads(&part.value, fields, budget, reads, complete)?;
            }
        }
        ExprKind::Local(_)
        | ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
    }
    Ok(())
}

/// Counts every AST node and auxiliary list item the candidate clones, before cloning it.
fn charge_expression_tree(
    expression: &crate::ast::Expr,
    budget: &mut Budget,
) -> Result<(), StopReason> {
    charge_expression_tree_at_depth(expression, budget, 0)
}

fn charge_expression_tree_at_depth(
    expression: &crate::ast::Expr,
    budget: &mut Budget,
    depth: usize,
) -> Result<(), StopReason> {
    use crate::ast::ExprKind;

    let at = expression.origin.primary().bci();
    if depth > build::MAX_VALUE_DEPTH {
        return Err(StopReason::Interrupted {
            code: crate::stop::RECURSION_BOUND_CODE,
            at: Some(at),
        });
    }
    crate::stop::charge(
        budget,
        jarde_reader::budget::CountedBudgetDimension::IrItems,
        1,
        Some(at),
    )?;
    crate::stop::poll(budget, Some(at))?;
    match &expression.kind {
        ExprKind::Call { receiver, args, .. } => {
            if let Some(receiver) = receiver {
                charge_expression_tree_at_depth(receiver, budget, depth + 1)?;
            }
            for arg in args {
                charge_expression_tree_at_depth(arg, budget, depth + 1)?;
            }
        }
        ExprKind::New {
            qualifier, args, ..
        } => {
            if let Some(qualifier) = qualifier {
                charge_expression_tree_at_depth(qualifier, budget, depth + 1)?;
            }
            for arg in args {
                charge_expression_tree_at_depth(arg, budget, depth + 1)?;
            }
        }
        ExprKind::Lambda { params, body } => {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                u64::try_from(params.len()).unwrap_or(u64::MAX),
                Some(at),
            )?;
            match body {
                crate::ast::LambdaBody::Expression(body) => {
                    charge_expression_tree_at_depth(body, budget, depth + 1)?
                }
                // The block's statements and their operand expressions are cloned with the lambda.
                crate::ast::LambdaBody::Block(stmts) => {
                    crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::IrItems,
                        u64::try_from(stmts.len()).unwrap_or(u64::MAX),
                        Some(at),
                    )?;
                    for_each_statement_parts(stmts, &mut |part| {
                        if let StatementPart::Expression(expression) = part {
                            charge_expression_tree_at_depth(expression, budget, depth + 1)?;
                        }
                        Ok(())
                    })?
                }
            }
        }
        ExprKind::LocalAssign {
            value: qualifier, ..
        }
        | ExprKind::MethodReference { qualifier, .. }
        | ExprKind::ArrayLength { array: qualifier }
        | ExprKind::Cast {
            value: qualifier, ..
        }
        | ExprKind::InstanceOf {
            value: qualifier, ..
        }
        | ExprKind::Not { value: qualifier }
        | ExprKind::Neg { value: qualifier }
        | ExprKind::PostfixUpdate {
            target: qualifier, ..
        }
        | ExprKind::PrefixUpdate {
            target: qualifier, ..
        } => {
            charge_expression_tree_at_depth(qualifier, budget, depth + 1)?;
        }
        ExprKind::ArrayAssign { target, value, .. } => {
            charge_expression_tree_at_depth(target, budget, depth + 1)?;
            charge_expression_tree_at_depth(value, budget, depth + 1)?;
        }
        ExprKind::Field { receiver, .. } => {
            charge_expression_tree_at_depth(receiver, budget, depth + 1)?;
        }
        ExprKind::Index { array, index } => {
            charge_expression_tree_at_depth(array, budget, depth + 1)?;
            charge_expression_tree_at_depth(index, budget, depth + 1)?;
        }
        ExprKind::NewArray {
            lengths,
            initializers,
            ..
        } => {
            for length in lengths {
                charge_expression_tree_at_depth(length, budget, depth + 1)?;
            }
            if let Some(initializers) = initializers {
                for value in initializers {
                    charge_expression_tree_at_depth(value, budget, depth + 1)?;
                }
            }
        }
        ExprKind::Binary { left, right, .. } => {
            charge_expression_tree_at_depth(left, budget, depth + 1)?;
            charge_expression_tree_at_depth(right, budget, depth + 1)?;
        }
        ExprKind::Conditional {
            test,
            when_true,
            when_false,
        } => {
            charge_expression_tree_at_depth(test, budget, depth + 1)?;
            charge_expression_tree_at_depth(when_true, budget, depth + 1)?;
            charge_expression_tree_at_depth(when_false, budget, depth + 1)?;
        }
        ExprKind::IntegerSwitch {
            selector,
            arms,
            default,
        } => {
            charge_expression_tree_at_depth(selector, budget, depth + 1)?;
            for arm in arms {
                charge_expression_tree_at_depth(&arm.value, budget, depth + 1)?;
            }
            charge_expression_tree_at_depth(default, budget, depth + 1)?;
        }
        ExprKind::TypeSwitch {
            selector,
            arms,
            default,
        } => {
            charge_expression_tree_at_depth(selector, budget, depth + 1)?;
            for arm in arms {
                let pattern_nodes = arm.label.pattern_node_count();
                if pattern_nodes > 1 {
                    crate::stop::charge(
                        budget,
                        jarde_reader::budget::CountedBudgetDimension::IrItems,
                        u64::try_from(pattern_nodes).unwrap_or(u64::MAX),
                        Some(at),
                    )?;
                }
                for expression in arm.expressions() {
                    charge_expression_tree_at_depth(expression, budget, depth + 1)?;
                }
            }
            if let Some(default) = default {
                charge_expression_tree_at_depth(default, budget, depth + 1)?;
            }
        }
        ExprKind::Concat { parts } => {
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                u64::try_from(parts.len()).unwrap_or(u64::MAX),
                Some(at),
            )?;
            for part in parts {
                charge_expression_tree_at_depth(&part.value, budget, depth + 1)?;
            }
        }
        ExprKind::Integer(_)
        | ExprKind::IntegerConstantName { .. }
        | ExprKind::Local(_)
        | ExprKind::Boolean(_)
        | ExprKind::Long(_)
        | ExprKind::Float(_)
        | ExprKind::Double(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::ClassLiteral { .. }
        | ExprKind::Path(_)
        | ExprKind::QualifiedThis { .. }
        | ExprKind::Super { .. } => {}
    }
    Ok(())
}

fn class_initializer_statement_kind(kind: &crate::ast::StmtKind) -> ClassInitializerStatementKind {
    use crate::ast::StmtKind;

    match kind {
        StmtKind::Declare { .. } => ClassInitializerStatementKind::Declaration,
        StmtKind::Assign { .. } => ClassInitializerStatementKind::LocalAssignment,
        StmtKind::Expr(_) => ClassInitializerStatementKind::Expression,
        StmtKind::FieldAssign { .. } => ClassInitializerStatementKind::UnattributedFieldWrite,
        StmtKind::IndexAssign { .. } => ClassInitializerStatementKind::ArrayWrite,
        StmtKind::ConstructorCall { .. } => ClassInitializerStatementKind::ConstructorCall,
        StmtKind::Return { .. } => ClassInitializerStatementKind::Return,
        StmtKind::Throw { .. } => ClassInitializerStatementKind::Throw,
        // An `assert` never reaches a `<clinit>` the build produced (the fold that writes it runs
        // on retained copies for class-source projection), and the category that fits its halves
        // if one ever does is the expression one.
        StmtKind::Assert { .. } => ClassInitializerStatementKind::Expression,
        StmtKind::If { .. } => ClassInitializerStatementKind::Conditional,
        StmtKind::While { .. }
        | StmtKind::For { .. }
        | StmtKind::ForEach { .. }
        | StmtKind::DoWhile { .. }
        | StmtKind::Break { .. }
        | StmtKind::Continue { .. } => ClassInitializerStatementKind::Loop,
        StmtKind::Switch { .. } => ClassInitializerStatementKind::Switch,
        StmtKind::Try { .. } => ClassInitializerStatementKind::Try,
        StmtKind::Synchronized { .. } => ClassInitializerStatementKind::Synchronized,
        StmtKind::Fallback { .. } => ClassInitializerStatementKind::Fallback,
    }
}

/// One category's materialization across the several plans that publish into it.
///
/// `RuleDetails` is one category and nine rules: the phase delivers their records in one order, and
/// the category is `Complete` only when it reached the end of every one of them. The accumulator is
/// where "reached the end" of several materializations becomes the one state the list states, and it
/// never deletes a record an earlier plan delivered.
struct Delivery {
    /// Whether the phase reached the end of every plan seen so far.
    complete: bool,
    /// How many owning records the category holds so far.
    records: u64,
}

impl Delivery {
    /// A category nothing has been materialized for yet, in a phase that has not stopped.
    fn new(phase: &EvidencePhase) -> Self {
        Self {
            complete: !phase.stopped(),
            records: 0,
        }
    }

    /// Takes one plan's materialization into the category's own account.
    fn take<T>(&mut self, (records, reached): (Vec<T>, Materialized)) -> Vec<T> {
        self.records = self
            .records
            .saturating_add(u64::try_from(records.len()).unwrap_or(u64::MAX));
        if !matches!(reached, Materialized::Complete) {
            self.complete = false;
        }
        records
    }

    /// The same, for a plan that publishes at most one record.
    fn take_one<T>(&mut self, (record, reached): (Option<T>, Materialized)) -> Option<T> {
        self.take((record.into_iter().collect::<Vec<T>>(), reached))
            .into_iter()
            .next()
    }

    /// What the category reached, as the list states it.
    fn reached(&self) -> Materialized {
        if self.complete {
            Materialized::Complete
        } else if self.records == 0 {
            Materialized::None
        } else {
            Materialized::Partial {
                delivered: self.records,
            }
        }
    }
}

/// One replaced name, as a selected `NameDetails` category states it.
fn aliased_name(name: &crate::names::RenderedName) -> crate::names::RenderedName {
    crate::demand_counts::record_built(RecoveryEvidenceKind::NameDetails);
    name.clone()
}

/// One count as the report states it.
fn count_of(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Whether one region is inside the selected driver range.
///
/// The range selects the records that *intersect* it and a record is kept or dropped as a unit: the
/// region's own blocks are the positions it states for itself.
fn in_driver_range(region: &Region, range: Option<crate::evidence::BytecodeRange>) -> bool {
    range.is_none_or(|range| range.intersects_any(region.blocks().iter().map(|block| block.bci())))
}

/// A private evidence source; owning public records are built only after the phase pays.
enum RegionRecordSource<'a> {
    Region(&'a Region),
    DeadLoopHandler(&'a crate::guard::DeadLoopTransferHandler),
}

/// One region record, with its fallbacks stated: what a selected `RegionDetails` category holds for
/// one region, built when the evidence phase materializes it.
///
/// The construction is counted **here**, in the function that builds the record, rather than at the
/// call site: a record built anywhere and then dropped is a record that was built, and the port
/// (`crate::demand_counts`) exists to say so.
fn region_record(region: &Region) -> RegionRecord {
    crate::demand_counts::record_built(RecoveryEvidenceKind::RegionDetails);
    let blocks: Vec<u32> = region.blocks().iter().map(|block| block.bci()).collect();
    let reasons = region.fallbacks();
    RegionRecord {
        bci: blocks
            .first()
            .copied()
            .or(match region {
                Region::SwitchBreak { source_bci, .. } => Some(*source_bci),
                _ => None,
            })
            .unwrap_or(0),
        structured: region.is_structured(),
        blocks,
        code: reasons.first().map(FallbackReason::code),
        message: reasons.first().map(FallbackReason::message),
        rule: region.rule(),
    }
}

impl EvidencePayload for RecoveryReport {
    /// How many owning records of one category this report holds right now.
    ///
    /// The count is read off the payload itself — the same fields the status list is checked against
    /// — so the check cannot drift from what a caller receives.
    fn owning_records(&self, kind: RecoveryEvidenceKind) -> u64 {
        match kind {
            RecoveryEvidenceKind::SourceMap => count_of(self.source_map.len()),
            RecoveryEvidenceKind::RegionDetails => count_of(self.regions.len()),
            RecoveryEvidenceKind::RuleDetails => count_of(
                self.lambdas.len()
                    + self.concats.len()
                    + self.accessors.len()
                    + self.bridges.len()
                    + self.news.len()
                    + self.fields.len()
                    + self.enum_switches.len()
                    + usize::from(self.init.is_some())
                    + usize::from(self.declaration.is_some()),
            ),
            RecoveryEvidenceKind::NameDetails => count_of(self.aliased_names.len()),
            // The read evidence a presentation consumed is published beside this report by the entry
            // that performed the read: this layer materializes none of it yet.
            RecoveryEvidenceKind::ReadDetails => 0,
            RecoveryEvidenceKind::ProofObligations => count_of(self.proof_obligations.len()),
        }
    }
}

/// The content of a committed artifact, from the statements its emission wrote: an artifact that
/// holds only the envelope, the reasons and the quoted bytecode is [`RecoveryContent::ExplanationOnly`],
/// and one statement the emitter spelled as Java makes it [`RecoveryContent::ContainsStatements`].
fn content_of(emitted: &Emitted) -> RecoveryContent {
    if emitted.statements == 0 {
        RecoveryContent::ExplanationOnly
    } else {
        RecoveryContent::ContainsStatements
    }
}

#[cfg(test)]
mod verified_recovery_request_tests {
    use super::generic_void_parameter_census_tests::limits;
    use super::*;
    use crate::facts::{DeclaringClass, MethodFacts};
    use jarde_reader::view::{LayoutMode, MultiReleasePolicy, RuntimeProfile};

    const CLASS: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
    );

    fn java_8() -> RuntimeProfile {
        RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        }
    }

    /// The same-run request over the analyzed fixture body: the payload is the analysis' own, and
    /// the facts and profile state what that analysis read.
    fn request<'a>(
        analysis: &'a jarde_jvm::method_ir::MethodIrAnalysis,
        facts: &'a RecoveryFacts,
    ) -> CallerPreviewRequest<'a> {
        CallerPreviewRequest::new(analysis.ir(), facts, crate::pass::JAVA_8, java_8())
    }

    #[test]
    fn a_verified_request_recovers_through_the_kernel_and_never_states_read_provenance() {
        let (analysis, _) =
            super::generic_void_parameter_census_tests::analyzed(CLASS, "finContinue", "([I)I", 1);
        let facts = RecoveryFacts::new(
            MethodFacts::new("finContinue", "([I)I", 1)
                .with_access_flags(8)
                .with_declaring_class(DeclaringClass::new("LoopTransferFinally", 0x21)),
        );
        let verified =
            VerifiedRecoveryRequest::try_from_analysis(&analysis, request(&analysis, &facts))
                .expect("the same-run request verifies");
        // A gate that publishes everything: publication is the gate's decision, and neither the
        // gate nor the check can turn this entry's report into a read-owning one.
        let mut gate = |_: &str, _: crate::ArtifactConfiguration| true;
        let method = verified.recover_method_verified(&mut Budget::new(limits()), Some(&mut gate));
        assert!(method.produced(), "{:?}", method.stop());
        assert_eq!(method.input_origin, RecoveryInputOrigin::CallerSupplied);
        assert!(method.artifact.binding().is_none());
        // The class-candidate entry is the same kernel over the same checked request.
        let class = verified.recover_class(
            &mut Budget::new(limits()),
            ClassSourceOptions::default(),
            Some(&mut gate),
        );
        assert!(class.report.produced(), "{:?}", class.report.stop());
        assert_eq!(
            class.report.input_origin,
            RecoveryInputOrigin::CallerSupplied
        );
        assert!(class.report.artifact.binding().is_none());
        // Both entries recover exactly what their preview counterparts recover from the same
        // request: the check decides who may ask, never what the kernel writes.
        let preview = recover(verified.preview(), &mut Budget::new(limits()));
        assert_eq!(preview.text, method.text);
        let preview_class = recover_for_class_source(
            verified.preview(),
            &mut Budget::new(limits()),
            ClassSourceOptions::default(),
            None,
        );
        assert_eq!(preview_class.report.text, class.report.text);
        assert_eq!(preview.input_origin, RecoveryInputOrigin::CallerSupplied);
        assert_eq!(
            preview_class.report.input_origin,
            RecoveryInputOrigin::CallerSupplied
        );
    }

    #[test]
    fn a_request_from_another_run_is_refused_with_the_typed_code() {
        let (first, _) =
            super::generic_void_parameter_census_tests::analyzed(CLASS, "finContinue", "([I)I", 1);
        let (second, _) =
            super::generic_void_parameter_census_tests::analyzed(CLASS, "finContinue", "([I)I", 1);
        let facts = RecoveryFacts::new(
            MethodFacts::new("finContinue", "([I)I", 1)
                .with_access_flags(8)
                .with_declaring_class(DeclaringClass::new("LoopTransferFinally", 0x21)),
        );
        let error = VerifiedRecoveryRequest::try_from_analysis(&first, request(&second, &facts))
            .expect_err("a payload of another analysis must be refused");
        assert!(
            matches!(
                &error,
                jarde_reader::error::Error::Unsupported { code, .. }
                    if code == "jre_recovery_inputs_inconsistent"
            ),
            "unexpected refusal: {error:?}"
        );
    }
}

#[cfg(test)]
mod generic_void_parameter_census_tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{Budget, BudgetDimension, CancellationToken, Limits};
    use jarde_reader::classfile::{InstructionFact, InstructionOperands, MethodCodeFacts};
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct CancelAfterLedgerEntries {
        entries: AtomicUsize,
        charges: AtomicUsize,
        previous_charge: AtomicUsize,
        last_charge: AtomicUsize,
        cancel_on_charge: Option<usize>,
        token: CancellationToken,
    }

    impl LedgerObserver for CancelAfterLedgerEntries {
        fn entry(&self, _site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
            self.entries.fetch_add(1, Ordering::Relaxed);
            if matches!(_site, LedgerSite::Charge(_)) {
                let charge = self.charges.fetch_add(1, Ordering::Relaxed) + 1;
                self.previous_charge.store(
                    self.last_charge.swap(charge, Ordering::Relaxed),
                    Ordering::Relaxed,
                );
                if self.cancel_on_charge == Some(charge) {
                    self.token.cancel();
                }
            }
        }

        fn refusal(&self, _site: LedgerSite, _dimension: Option<BudgetDimension>) {}
    }

    const FIXED: &[u8] = include_bytes!(
        "../../../tests/fixtures/cf11-structured-list-api/UpstreamNestedLoops.class"
    );
    const CONTROLS: &[u8] = include_bytes!(
        "../../../tests/fixtures/cf11-structured-list-controls/UpstreamNestedLoops.class"
    );
    const ORDINARY_TRY_LIST: &[u8] = include_bytes!(
        "../../../tests/fixtures/cf11-ordinary-try-list-generic/UpstreamNestedLoops.class"
    );
    const RESOURCE_GUARD: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P5TwoResources.class"
    );
    const INDEXED_LIST_CONTROLS: &[u8] = include_bytes!(
        "../../../tests/fixtures/java8/indexed-list-parameters/debug/NestedLoops2GenericControls.class"
    );

    pub(super) fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 100,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 10,
            method_bodies: 10,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 16,
            dependency_depth: 8,
            elapsed_millis: u64::MAX,
        }
    }

    pub(super) fn analyzed(
        bytes: &[u8],
        name: &str,
        descriptor: &str,
        parameter_slots: u16,
    ) -> (jarde_jvm::method_ir::MethodIrAnalysis, BTreeSet<u16>) {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
            .expect("the frozen CF11 class opens");
        let domain = LoadDomain {
            loader: LoaderId("app".to_owned()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let method = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: snapshot.id().clone(),
                },
                class_bytes: ClassBytesId {
                    digest: Digest(blake3::hash(bytes).to_hex().to_string()),
                    length: u64::try_from(bytes.len()).expect("fixture length fits"),
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
        };
        let analysis = analyze_method_ir(
            &[snapshot],
            &MethodAnalysisRequest {
                environment: ResolutionEnvironment {
                    runtime: RuntimeView {
                        physical: PhysicalView {
                            snapshot: method.owner.location.snapshot().clone(),
                            scope: PhysicalScope::SnapshotAll,
                        },
                        profile: RuntimeProfile {
                            java_release: 8,
                            multi_release: MultiReleasePolicy::Disabled,
                            layout: LayoutMode::Generic,
                        },
                        load_domain: domain.clone(),
                    },
                    domains: vec![domain],
                    providers: Vec::new(),
                },
                method,
                stages: AnalysisStage::ALL.to_vec(),
            },
            &mut budget,
        )
        .expect("the frozen CF11 method analyzes");
        let slots = crate::facts::MethodFacts::new(name, descriptor, parameter_slots)
            .with_access_flags(0x0001)
            .parameter_types()
            .into_keys()
            .collect();
        (analysis, slots)
    }
    fn rebuilt_code(
        code: &MethodCodeFacts,
        pairs: Vec<(InstructionFact, InstructionOperands)>,
        exception_handlers: Vec<jarde_reader::classfile::ExceptionHandlerFact>,
        exception_handler_count: u32,
    ) -> MethodCodeFacts {
        MethodCodeFacts::from_parts(
            code.max_stack,
            code.max_locals,
            code.code_span.clone(),
            pairs,
            exception_handlers,
            exception_handler_count,
            code.execution.clone(),
            code.stopped_at.clone(),
            code.debug().clone(),
        )
    }
    fn code_pairs(code: &MethodCodeFacts) -> Vec<(InstructionFact, InstructionOperands)> {
        code.instructions
            .iter()
            .cloned()
            .zip(code.operands().iter().cloned())
            .collect()
    }
    fn recovered_from_fixture(
        analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
    ) -> crate::region::Recovered {
        let ir = analysis.ir();
        let canonical = ir.canonical().expect("fixture has canonical CFG");
        let code = ir.code().expect("fixture has Code");
        let ssa = ir.ssa().expect("fixture has SSA");
        let operations = Operations::of(code, ir.constant_pool());
        let mut budget = Budget::new(limits());
        let view = crate::normal_flow::NormalFlowView::build(canonical, &mut budget)
            .expect("normal-flow view completes");
        let mut recovered = crate::region::recover(
            crate::region::RegionRecoveryInput {
                canonical,
                view: &view,
                ssa,
                operations: &operations,
                pool: ir.constant_pool(),
                chains: &crate::concat::Plan::empty(),
                sites: &crate::init::Sites::empty(),
                code,
                method_synchronized: Some(false),
                return_is_boolean: false,
                profile: &crate::pass::JAVA_8,
                guarded_type_switch: None,
            },
            &mut budget,
        )
        .expect("region recovery completes");
        crate::region::project_string_switches(&mut recovered, ir, &mut budget)
            .expect("string switch projection completes");
        recovered
    }
    fn ordinary_scope_from_fixture(
        analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
    ) -> crate::region::OrdinaryTryListScope {
        let recovered = recovered_from_fixture(analysis);
        let ir = analysis.ir();
        let canonical = ir.canonical().expect("fixture has canonical CFG");
        let code = ir.code().expect("fixture has Code");
        let mut budget = Budget::new(limits());
        let scope =
            crate::region::ordinary_try_list_scope(&recovered, canonical, code, &mut budget)
                .expect("ordinary try scope check completes");
        scope.expect("fixture has one certified ordinary try row")
    }
    fn refused(
        code: &MethodCodeFacts,
        ssa: &SsaTable,
        operations: &Operations,
        slots: &BTreeSet<u16>,
    ) {
        assert!(
            generic_void_unread_parameter_slots(
                code,
                ssa,
                operations,
                slots,
                &mut Budget::new(limits())
            )
            .expect("a conservative refusal is not a stop")
            .is_none()
        );
    }

    #[test]
    fn projection_core_is_same_run_bounded_and_independent_of_evidence() {
        let class = include_bytes!(
            "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        );
        let (analysis, _) = analyzed(class, "finContinue", "([I)I", 1);
        let facts = crate::facts::RecoveryFacts::new(
            crate::facts::MethodFacts::new("finContinue", "([I)I", 1)
                .with_access_flags(8)
                .with_declaring_class(crate::facts::DeclaringClass::new(
                    "LoopTransferFinally",
                    0x21,
                )),
        );
        let base = RecoveryRequest::new(
            analysis.ir(),
            &facts,
            crate::pass::JAVA_8,
            jarde_reader::view::RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: jarde_reader::view::LayoutMode::Generic,
            },
        );
        let ordinary = recover_for_class_source(
            &base,
            &mut Budget::new(limits()),
            ClassSourceOptions::default(),
            None,
        );
        assert!(ordinary.report.produced());
        assert!(ordinary.report.projection_proof.is_none());
        assert!(
            ordinary.candidates.ast.is_none(),
            "no requested AST consumer"
        );
        // A conservative filter may retain a lexical false positive, but cannot prove a class
        // relation. These raw names are supplied facts, not evidence publication options.
        let types: &[&[u8]] = &[b"p/int"];
        let request = base.with_projection_types(types);
        let before = crate::demand_counts::snapshot();
        let essential = recover(&request, &mut Budget::new(limits()));
        let built = before.since(crate::demand_counts::snapshot());
        assert_eq!(
            built,
            crate::demand_counts::Built::default(),
            "no optional owning records"
        );
        assert!(
            essential.source_map.is_empty()
                && essential.regions.is_empty()
                && essential.news.is_empty()
        );
        for kind in [
            RecoveryEvidenceKind::SourceMap,
            RecoveryEvidenceKind::RegionDetails,
            RecoveryEvidenceKind::RuleDetails,
        ] {
            assert_eq!(
                essential.evidence.state(kind),
                crate::evidence::EvidenceState::NotRequested
            );
        }
        assert!(!essential.projection_origins().is_empty());
        assert!(essential.projection_regions_structured());
        assert!(essential.projection_has_own_origin());
        assert!(essential.projection_declaration_presented());
        for selection in [
            RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
            RecoveryEvidenceRequest::all(),
            RecoveryEvidenceRequest::all()
                .with_driver_bci_range(crate::evidence::BytecodeRange::new(45, 47)),
        ] {
            let report = recover(
                &request.clone().with_evidence(selection),
                &mut Budget::new(limits()),
            );
            assert_eq!(essential.text, report.text);
            assert_eq!(essential.projection_proof, report.projection_proof);
        }
        assert_eq!(ordinary.report.text, essential.text);
        // Physically missing origins remain missing; public SourceMap cannot fill them in.
        let mut missing = recover(
            &request.with_evidence(RecoveryEvidenceRequest::all()),
            &mut Budget::new(limits()),
        );
        assert!(!missing.source_map.is_empty());
        let member = analysis.ir().declaration().unwrap().identity();
        let bci = missing
            .projection_origins()
            .iter()
            .find_map(|segment| {
                let bci = segment.origin().primary().bci();
                crate::source_proof::family_recovery_token_span(
                    member,
                    &missing,
                    bci,
                    bci,
                    "int",
                    &mut Budget::new(limits()),
                )
                .unwrap()
                .is_some()
                .then_some(bci)
            })
            .expect("a real own-method token is proved before removing its necessary origins");
        missing.projection_proof.as_mut().unwrap().origins.clear();
        assert!(
            crate::source_proof::family_recovery_token_span(
                member,
                &missing,
                bci,
                bci,
                "int",
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn loop_transfer_handler_evidence_obeys_selection_and_driver_block_range() {
        let class = include_bytes!(
            "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        );
        for name in ["finContinue", "finBreak"] {
            let (analysis, _) = analyzed(class, name, "([I)I", 1);
            let facts = crate::facts::RecoveryFacts::new(
                crate::facts::MethodFacts::new(name, "([I)I", 1)
                    .with_access_flags(0x0008)
                    .with_declaring_class(crate::facts::DeclaringClass::new(
                        "LoopTransferFinally",
                        0x0021,
                    )),
            );
            let request = RecoveryRequest::new(
                analysis.ir(),
                &facts,
                crate::pass::JAVA_8,
                jarde_reader::view::RuntimeProfile {
                    java_release: 8,
                    multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                    layout: jarde_reader::view::LayoutMode::Generic,
                },
            );
            let all = recover(
                &request
                    .clone()
                    .with_evidence(RecoveryEvidenceRequest::all()),
                &mut Budget::new(limits()),
            );
            assert_eq!(all.quality, Quality::Structured, "{}", all.text);
            assert_eq!(all.regions.len(), 4);
            assert_eq!(
                all.regions.iter().filter(|region| region.bci == 45).count(),
                1
            );
            assert!(all.rules.contains(&crate::pass::FINALLY.rule()));
            let essential = recover(&request, &mut Budget::new(limits()));
            assert_eq!(essential.text, all.text);
            assert!(essential.regions.is_empty() && essential.rules.is_empty());
            for (range, expected) in [
                (crate::evidence::BytecodeRange::new(45, 47), vec![45]),
                (crate::evidence::BytecodeRange::new(47, 50), vec![]),
                (crate::evidence::BytecodeRange::new(10, 12), vec![10]),
            ] {
                let report = recover(
                    &request
                        .clone()
                        .with_evidence(RecoveryEvidenceRequest::all().with_driver_bci_range(range)),
                    &mut Budget::new(limits()),
                );
                assert_eq!(report.text, all.text);
                assert_eq!(
                    report
                        .regions
                        .iter()
                        .map(|region| region.bci)
                        .collect::<Vec<_>>(),
                    expected
                );
                assert!(
                    report.rules.contains(&crate::pass::FINALLY.rule()),
                    "rule index describes the same committed body across driver ranges"
                );
                assert_eq!(
                    report.evidence.state(RecoveryEvidenceKind::RegionDetails),
                    crate::evidence::EvidenceState::Complete
                );
            }
        }
    }

    #[test]
    fn complete_fixed_void_census_keeps_phi_and_every_formal_read() {
        let (analysis, parameter_slots) =
            analyzed(FIXED, "test", "(Ljava/util/List;Ljava/util/List;)V", 3);
        let ir = analysis.ir();
        let code = ir.code().expect("the fixed method has Code");
        let ssa = ir.ssa().expect("the fixed method has SSA");
        let operations = Operations::of(code, ir.constant_pool());
        assert!(ssa.blocks().len() > 1, "fixture must stay multi-block");
        assert!(!ssa.phis().is_empty(), "fixture must retain a real SSA phi");
        assert_eq!(parameter_slots, BTreeSet::from([1, 2]));

        let (unread, reads, receivers) = generic_void_unread_parameter_slots(
            code,
            ssa,
            &operations,
            &parameter_slots,
            &mut Budget::new(limits()),
        )
        .expect("the census completes")
        .expect("the complete physical body is internally closed");
        assert!(
            unread.is_empty(),
            "all exact List formals have physical reads"
        );
        assert_eq!(
            reads,
            vec![(1, 0), (2, 27), (2, 76), (1, 88), (2, 103), (1, 112)],
            "parameter reads retain their physical occurrences"
        );
        assert_eq!(
            receivers
                .iter()
                .map(|call| (call.parameter_slot, call.load_bci, call.call_bci))
                .collect::<Vec<_>>(),
            vec![
                (1, 0, 1),
                (2, 27, 28),
                (2, 76, 79),
                (1, 88, 91),
                (2, 103, 104),
                (1, 112, 113),
            ],
            "only direct single-use List receiver loads enter the receiver subset"
        );
    }

    #[test]
    fn fixed_census_refuses_physical_inventory_and_operation_disagreements() {
        let (analysis, slots) = analyzed(FIXED, "test", "(Ljava/util/List;Ljava/util/List;)V", 3);
        let ir = analysis.ir();
        let code = ir.code().unwrap();
        let ssa = ir.ssa().unwrap();
        let pool = ir.constant_pool();

        let mut missing = code_pairs(code);
        missing.pop();
        let missing = rebuilt_code(
            code,
            missing,
            code.exception_handlers.clone(),
            code.exception_handler_count,
        );
        let missing_ops = Operations::of(&missing, pool);
        refused(&missing, ssa, &missing_ops, &slots);

        let mut duplicate = code_pairs(code);
        duplicate.push(duplicate[0].clone());
        let duplicate = rebuilt_code(
            code,
            duplicate,
            code.exception_handlers.clone(),
            code.exception_handler_count,
        );
        let duplicate_ops = Operations::of(&duplicate, pool);
        refused(&duplicate, ssa, &duplicate_ops, &slots);

        let mut wrong_bci = code_pairs(code);
        wrong_bci[0].0.bci = u32::MAX;
        let wrong_bci = rebuilt_code(
            code,
            wrong_bci,
            code.exception_handlers.clone(),
            code.exception_handler_count,
        );
        let wrong_bci_ops = Operations::of(&wrong_bci, pool);
        refused(&wrong_bci, ssa, &wrong_bci_ops, &slots);

        let mut wrong_opcode = code_pairs(code);
        wrong_opcode[0].0.opcode = 0x19;
        wrong_opcode[0].1.effective_opcode = 0x19;
        let wrong_opcode = rebuilt_code(
            code,
            wrong_opcode,
            code.exception_handlers.clone(),
            code.exception_handler_count,
        );
        let wrong_opcode_ops = Operations::of(&wrong_opcode, pool);
        refused(&wrong_opcode, ssa, &wrong_opcode_ops, &slots);
    }

    #[test]
    fn fixed_read_is_not_unread_when_the_invoke_target_is_unknown() {
        let (analysis, slots) = analyzed(FIXED, "test", "(Ljava/util/List;Ljava/util/List;)V", 3);
        let ir = analysis.ir();
        let code = ir.code().unwrap();
        let ssa = ir.ssa().unwrap();
        let pool = ir.constant_pool();
        let mut pairs = code_pairs(code);
        let call = pairs
            .iter_mut()
            .find(|(instruction, _)| instruction.bci == 79)
            .expect("the List.add invoke is at BCI 79");
        call.0.constant_pool_index = None;
        call.1.constant_pool_index = None;
        let unknown_target = rebuilt_code(
            code,
            pairs,
            code.exception_handlers.clone(),
            code.exception_handler_count,
        );
        let operations = Operations::of(&unknown_target, pool);
        let (unread, reads, receivers) = generic_void_unread_parameter_slots(
            &unknown_target,
            ssa,
            &operations,
            &slots,
            &mut Budget::new(limits()),
        )
        .expect("the operation inventory remains complete")
        .expect("unknown call identity does not falsify physical read evidence");
        assert!(unread.is_empty());
        assert!(reads.contains(&(2, 76)), "the formal read remains counted");
        assert!(
            !receivers
                .iter()
                .any(|call| call.parameter_slot == 2 && call.load_bci == 76),
            "unknown invoke identity cannot be claimed as a proved receiver edge"
        );
    }

    #[test]
    fn real_parameter_reassignment_and_handler_facts_refuse_the_list_census() {
        for (name, descriptor) in [
            ("reassigned", "(Ljava/util/List;Ljava/util/List;)V"),
            ("handled", "(Ljava/util/List;Ljava/util/List;)V"),
        ] {
            let (analysis, slots) = analyzed(CONTROLS, name, descriptor, 3);
            let ir = analysis.ir();
            let code = ir.code().expect("control method has Code");
            let ssa = ir.ssa().expect("control method has SSA");
            let operations = Operations::of(code, ir.constant_pool());
            refused(code, ssa, &operations, &slots);
        }
    }

    #[test]
    fn exact_named_try_scope_scans_catch_and_protected_effects_together() {
        let (analysis, slots) = analyzed(
            CONTROLS,
            "handled",
            "(Ljava/util/List;Ljava/util/List;)V",
            3,
        );
        let ir = analysis.ir();
        let code = ir.code().expect("control method has Code");
        let ssa = ir.ssa().expect("control method has SSA");
        let operations = Operations::of(code, ir.constant_pool());
        let [row] = code.exception_handlers.as_slice() else {
            panic!("fixture uses one ordinary named catch row");
        };
        let scope = crate::region::OrdinaryTryListScope {
            ordinal: row.ordinal,
            catch_type_index: row.catch_type_index.expect("the row is named"),
            handler_bci: row.handler_bci,
            start_bci: row.start_bci,
            end_bci: row.end_bci,
        };
        let mut complete_budget = Budget::new(limits());
        let Some((unread, reads, _)) = generic_void_unread_parameter_slots_with_scope(
            code,
            ssa,
            &operations,
            &slots,
            Some(&scope),
            &mut complete_budget,
        )
        .expect("complete try census") else {
            panic!("the exact row admits one complete physical census");
        };
        assert!(unread.is_empty());
        assert!(reads.iter().any(|(slot, _)| *slot == 1));
        assert!(reads.iter().any(|(slot, _)| *slot == 2));

        let completed_usage = complete_budget.usage();
        assert!(
            completed_usage.analysis_steps > u64::try_from(code.instructions.len()).unwrap(),
            "the later stop is reached after the physical body scan has begun"
        );
        let mut late_limits = limits();
        late_limits.ir_items = completed_usage.ir_items;
        late_limits.analysis_steps = completed_usage.analysis_steps.saturating_sub(1);
        assert!(matches!(
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                &operations,
                &slots,
                Some(&scope),
                &mut Budget::new(late_limits),
            ),
            Err(StopReason::Budget { .. })
        ));

        assert!(completed_usage.ir_items > 0);
        let mut late_ir_limits = limits();
        late_ir_limits.ir_items = completed_usage.ir_items - 1;
        assert!(matches!(
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                &operations,
                &slots,
                Some(&scope),
                &mut Budget::new(late_ir_limits),
            ),
            Err(StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                ..
            })
        ));

        let mut wrong_range = scope;
        wrong_range.end_bci = wrong_range.end_bci.saturating_add(1);
        assert!(
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                &operations,
                &slots,
                Some(&wrong_range),
                &mut Budget::new(limits()),
            )
            .expect("row mismatch is a refusal")
            .is_none()
        );

        let mut wrong_effect_rows = code.exception_handlers.clone();
        wrong_effect_rows[0].ordinal = wrong_effect_rows[0].ordinal.wrapping_add(1);
        let wrong_effect_code = rebuilt_code(
            code,
            code_pairs(code),
            wrong_effect_rows,
            code.exception_handler_count,
        );
        let mut wrong_effect_scope = scope;
        wrong_effect_scope.ordinal = wrong_effect_code.exception_handlers[0].ordinal;
        assert!(
            generic_void_unread_parameter_slots_with_scope(
                &wrong_effect_code,
                ssa,
                &operations,
                &slots,
                Some(&wrong_effect_scope),
                &mut Budget::new(limits()),
            )
            .expect("handler effect disagreement is a refusal")
            .is_none()
        );

        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let mut cancelled_budget = Budget::with_cancellation_token(limits(), cancellation);
        assert!(matches!(
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                &operations,
                &slots,
                Some(&scope),
                &mut cancelled_budget,
            ),
            Err(StopReason::Cancelled { .. })
        ));

        let observed_token = CancellationToken::new();
        let observer = Arc::new(CancelAfterLedgerEntries {
            entries: AtomicUsize::new(0),
            charges: AtomicUsize::new(0),
            previous_charge: AtomicUsize::new(0),
            last_charge: AtomicUsize::new(0),
            cancel_on_charge: None,
            token: observed_token.clone(),
        });
        let mut observed_budget = Budget::with_cancellation_token(limits(), observed_token);
        let ledger = OperationLedger::new(&observed_budget).with_observer(observer.clone());
        observed_budget.with_ledger(ledger, UsageOwner::Methods);
        assert!(
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                &operations,
                &slots,
                Some(&scope),
                &mut observed_budget,
            )
            .expect("observed full census")
            .is_some()
        );
        let full_charge_count = observer.charges.load(Ordering::Relaxed);
        assert!(full_charge_count > 10, "census has a meaningful late point");
        let late_cancel_at = observer.previous_charge.load(Ordering::Relaxed);
        assert!(late_cancel_at > 0, "a later checkpoint follows this charge");

        let late_token = CancellationToken::new();
        let late_observer = Arc::new(CancelAfterLedgerEntries {
            entries: AtomicUsize::new(0),
            charges: AtomicUsize::new(0),
            previous_charge: AtomicUsize::new(0),
            last_charge: AtomicUsize::new(0),
            cancel_on_charge: Some(late_cancel_at),
            token: late_token.clone(),
        });
        let mut late_budget = Budget::with_cancellation_token(limits(), late_token);
        let ledger = OperationLedger::new(&late_budget).with_observer(late_observer.clone());
        late_budget.with_ledger(ledger, UsageOwner::Methods);
        assert!(matches!(
            generic_void_unread_parameter_slots_with_scope(
                code,
                ssa,
                &operations,
                &slots,
                Some(&scope),
                &mut late_budget,
            ),
            Err(StopReason::Cancelled { .. })
        ));
        assert_eq!(
            late_observer.charges.load(Ordering::Relaxed),
            late_cancel_at,
            "the observer cancels during the selected successful Charge entry"
        );
    }

    #[test]
    fn invoke_receiver_census_uses_consumed_stack_depth_not_stack_zero() {
        let (analysis, _) = analyzed(
            INDEXED_LIST_CONTROLS,
            "voidGetCastString",
            "(Ljava/util/List;)V",
            1,
        );
        let ir = analysis.ir();
        let code = ir.code().expect("fixture method has Code");
        let ssa = ir.ssa().expect("fixture method has SSA");
        let operations = Operations::of(code, ir.constant_pool());

        let mut saw_nonzero_size_receiver = false;
        let mut saw_distinct_get_argument = false;
        for block in ssa.blocks() {
            for instruction in block.instructions() {
                let Some(Operation::Invoke(target)) = operations.get(instruction.bci()) else {
                    continue;
                };
                if target.name() != "size" && target.name() != "get" {
                    continue;
                }
                let receiver = generic_void_invoke_receiver_value(
                    instruction.opcode(),
                    target,
                    instruction.reads(),
                    &mut Budget::new(limits()),
                    instruction.bci(),
                )
                .expect("complete invoke operands do not stop")
                .expect("instance call has a closed receiver operand");
                if target.name() == "size" {
                    assert!(
                        instruction
                            .reads()
                            .iter()
                            .any(|(slot, value)| *slot == Slot::Stack(1) && *value == receiver)
                    );
                    saw_nonzero_size_receiver = true;
                } else {
                    let argument = instruction.reads().iter().find_map(|(slot, value)| {
                        (matches!(slot, Slot::Stack(_)) && *value != receiver).then_some(*value)
                    });
                    assert!(argument.is_some(), "get has a distinct argument operand");
                    assert_ne!(receiver, argument.expect("checked above"));
                    saw_distinct_get_argument = true;
                }
            }
        }
        assert!(
            saw_nonzero_size_receiver,
            "size receiver is retained above i"
        );
        assert!(
            saw_distinct_get_argument,
            "an invoke argument is not accepted as its receiver"
        );
    }

    #[test]
    fn ordinary_try_list_scope_is_reached_by_the_real_method_recovery() {
        // These are physical Java 8 classfile methods. Their only route through the handler-bearing
        // generic void gate is ordinary_try_list_scope followed by the full physical census.
        for (name, descriptor, parameter_slots) in [
            ("handled", "(Ljava/util/List;Ljava/util/List;)V", 3),
            ("tryStringBranch", "(Ljava/util/List;Ljava/util/List;)V", 3),
            ("tryIntegerBranch", "(Ljava/util/List;Ljava/util/List;)V", 3),
            (
                "tryStringRemovePrefix",
                "(Ljava/util/List;Ljava/util/List;Ljava/lang/Object;)V",
                4,
            ),
            (
                "tryStringNested",
                "(Ljava/util/List;Ljava/util/List;Ljava/util/List;)V",
                4,
            ),
        ] {
            let (analysis, _) = analyzed(ORDINARY_TRY_LIST, name, descriptor, parameter_slots);
            let scope = ordinary_scope_from_fixture(&analysis);
            let code = analysis.ir().code().unwrap();
            let row = &code.exception_handlers[0];
            assert_eq!(scope.ordinal, row.ordinal, "{name}");
            assert_eq!(
                scope.catch_type_index,
                row.catch_type_index.unwrap(),
                "{name}"
            );
            assert_eq!(scope.handler_bci, row.handler_bci, "{name}");
            assert_eq!(scope.start_bci, row.start_bci, "{name}");
            assert_eq!(scope.end_bci, row.end_bci, "{name}");
            let facts = crate::facts::RecoveryFacts::new(
                crate::facts::MethodFacts::new(name, descriptor, parameter_slots)
                    .with_access_flags(0x0001)
                    .with_declaring_class(crate::facts::DeclaringClass::new(
                        "UpstreamNestedLoops",
                        0x0021,
                    )),
            );
            let request = RecoveryRequest::new(
                analysis.ir(),
                &facts,
                crate::pass::JAVA_8,
                jarde_reader::view::RuntimeProfile {
                    java_release: 8,
                    multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                    layout: jarde_reader::view::LayoutMode::Generic,
                },
            );
            let recovered = recover_for_class_source(
                &request,
                &mut Budget::new(limits()),
                ClassSourceOptions {
                    prove_generic_return: true,
                    ..ClassSourceOptions::default()
                },
                None,
            );
            let Some(GenericReturnCandidate {
                value: GenericReturnValue::CompleteBody { .. },
                ..
            }) = recovered.candidates.generic_return
            else {
                panic!(
                    "{name}{descriptor} must enter the ordinary typed Try/prefix+foreach census: {:?}",
                    recovered.report.execution
                );
            };
        }
    }

    #[test]
    fn ordinary_try_list_scope_refuses_owner_and_physical_row_mutations() {
        let (analysis, _) = analyzed(
            ORDINARY_TRY_LIST,
            "tryStringBranch",
            "(Ljava/util/List;Ljava/util/List;)V",
            3,
        );
        let ir = analysis.ir();
        let canonical = ir.canonical().unwrap();
        let code = ir.code().unwrap();
        let recovered = recovered_from_fixture(&analysis);
        let mut budget = Budget::new(limits());
        assert!(
            crate::region::ordinary_try_list_scope(&recovered, canonical, code, &mut budget)
                .unwrap()
                .is_some()
        );

        let completed_scope_usage = budget.usage();
        assert!(completed_scope_usage.ir_items > 1);
        let mut low_inventory = limits();
        low_inventory.ir_items = completed_scope_usage.ir_items - 1;
        assert!(matches!(
            crate::region::ordinary_try_list_scope(
                &recovered,
                canonical,
                code,
                &mut Budget::new(low_inventory),
            ),
            Err(StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                ..
            })
        ));

        let mut missing_claim = recovered.clone();
        let missing_index = *missing_claim.claimed.iter().next().unwrap();
        assert!(missing_claim.claimed.remove(&missing_index));
        assert!(
            crate::region::ordinary_try_list_scope(
                &missing_claim,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none()
        );

        let mut substituted_claim = recovered.clone();
        let missing_index = *substituted_claim.claimed.iter().next().unwrap();
        assert!(substituted_claim.claimed.remove(&missing_index));
        let replacement_index = canonical.blocks().len();
        substituted_claim.claimed.insert(replacement_index);
        assert_eq!(substituted_claim.claimed.len(), recovered.claimed.len());
        assert!(
            crate::region::ordinary_try_list_scope(
                &substituted_claim,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none(),
            "a same-sized but substituted claimed-index set cannot certify the method"
        );

        let mut missing_owner = recovered.clone();
        missing_owner.regions.clear();
        missing_owner.claimed.clear();
        assert!(
            crate::region::ordinary_try_list_scope(
                &missing_owner,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none()
        );

        let mut duplicate_owner = recovered.clone();
        duplicate_owner
            .regions
            .push(duplicate_owner.regions[0].clone());
        assert!(
            crate::region::ordinary_try_list_scope(
                &duplicate_owner,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none()
        );

        let mut detached_catch = recovered.clone();
        assert!(
            crate::region::move_ordinary_try_catch_body_to_sibling_for_test(&mut detached_catch)
        );
        assert!(
            crate::region::ordinary_try_list_scope(
                &detached_catch,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none()
        );

        let mut nested_try = recovered.clone();
        let Some(Region::Try { body, .. }) = nested_try
            .regions
            .iter_mut()
            .find(|region| matches!(region, Region::Try { .. }))
        else {
            panic!("the positive fixture has a top-level ordinary try");
        };
        let Region::Sequence { regions } = body.as_mut() else {
            panic!("the ordinary try owns its prefix and loop as a sequence");
        };
        let Some(Region::Loop { body, .. }) = regions
            .iter_mut()
            .find(|region| matches!(region, Region::Loop { .. }))
        else {
            panic!("the ordinary try has a foreach loop");
        };
        body.push(Region::Try {
            prefix: Vec::new(),
            lead: (0, 0),
            body: Box::new(Region::Sequence {
                regions: Vec::new(),
            }),
            normal_exit_bci: None,
            catches: Vec::new(),
            transparent: None,
            named_dispatch: None,
        });
        assert!(
            crate::region::ordinary_try_list_scope(
                &nested_try,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none(),
            "a nested Try cannot inherit the outer row's certificate"
        );

        let (guard_analysis, _) = analyzed(RESOURCE_GUARD, "two", "()Ljava/lang/String;", 1);
        let guard_recovered = recovered_from_fixture(&guard_analysis);
        let guard = guard_recovered
            .regions
            .iter()
            .find(|region| matches!(region, Region::Guard { .. }))
            .expect("the resource fixture has a real Guard region")
            .clone();
        let mut nested_guard = recovered.clone();
        let Some(Region::Try { body, .. }) = nested_guard
            .regions
            .iter_mut()
            .find(|region| matches!(region, Region::Try { .. }))
        else {
            panic!("the positive fixture has a top-level ordinary try");
        };
        let Region::Sequence { regions } = body.as_mut() else {
            panic!("the ordinary try owns its prefix and loop as a sequence");
        };
        let Some(Region::Loop { body, .. }) = regions
            .iter_mut()
            .find(|region| matches!(region, Region::Loop { .. }))
        else {
            panic!("the ordinary try has a foreach loop");
        };
        body.push(guard);
        assert!(
            crate::region::ordinary_try_list_scope(
                &nested_guard,
                canonical,
                code,
                &mut Budget::new(limits())
            )
            .unwrap()
            .is_none(),
            "a nested Guard cannot inherit the outer row's certificate"
        );

        let row = code.exception_handlers[0].clone();
        for (rows, count) in [
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    rows[0].catch_type_index = None;
                    rows
                },
                1,
            ),
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    rows[0].catch_type_index = Some(row.catch_type_index.unwrap().wrapping_add(1));
                    rows
                },
                1,
            ),
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    rows[0].start_bci += 1;
                    rows
                },
                1,
            ),
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    rows[0].end_bci += 1;
                    rows
                },
                1,
            ),
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    let mut other_range = row.clone();
                    other_range.start_bci = code
                        .instructions
                        .iter()
                        .find(|instruction| {
                            instruction.bci > row.start_bci && instruction.bci < row.end_bci
                        })
                        .expect("the protected row spans multiple instruction boundaries")
                        .bci;
                    assert_ne!(other_range.start_bci, row.start_bci);
                    rows.push(other_range);
                    rows
                },
                2,
            ),
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    let mut other_type = row.clone();
                    other_type.catch_type_index = Some(
                        other_type
                            .catch_type_index
                            .expect("the accepted row is typed")
                            .wrapping_add(1),
                    );
                    rows.push(other_type);
                    rows
                },
                2,
            ),
            (
                {
                    let mut rows = code.exception_handlers.clone();
                    rows.push(row.clone());
                    rows
                },
                2,
            ),
        ] {
            let mutant = rebuilt_code(code, code_pairs(code), rows, count);
            assert!(
                crate::region::ordinary_try_list_scope(
                    &recovered,
                    canonical,
                    &mutant,
                    &mut Budget::new(limits())
                )
                .unwrap()
                .is_none()
            );
        }
    }
}

#[cfg(test)]
mod invoke_alias_projection_tests {
    use super::*;
    use crate::ast::{Expr, ExprKind, Stmt, StmtKind};
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };
    use std::collections::BTreeMap;

    fn member(name: &str) -> PhysicalMethodId {
        PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("invoke-alias-test".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("invoke-alias-test".to_owned()),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        }
    }

    fn target(owner: &str, name: &str, descriptor: &str) -> crate::facts::CallTarget {
        crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Static,
            owner,
            name,
            descriptor,
            false,
        )
    }

    /// Two static calls of the same owner at BCI 2 and 5, plus one call anchored in another
    /// member at BCI 2 that the plan must never touch.
    fn ast() -> (
        ClassSourceMethodAst,
        ClassSourceInvokeKey,
        ClassSourceInvokeKey,
    ) {
        let own = member("run");
        let foreign = member("other");
        let first_target = target("sample/Box", "pick", "(I)V");
        let second_target = target("sample/Box", "other", "(I)V");
        let first = ClassSourceInvokeKey {
            call_bci: 2,
            opcode: 0xb8,
            target: first_target.clone(),
        };
        let second = ClassSourceInvokeKey {
            call_bci: 5,
            opcode: 0xb8,
            target: second_target.clone(),
        };
        let call = |name: &str, bci: u32, method: Option<&PhysicalMethodId>| {
            let mut origin = crate::source_map::Origin::direct(bci);
            if let Some(method) = method {
                origin = origin.in_method(method);
            }
            Expr::new(
                ExprKind::Call {
                    receiver: Some(Box::new(Expr::direct(
                        ExprKind::Path("sample.Box".to_owned()),
                        0,
                    ))),
                    name: name.to_owned(),
                    args: vec![Expr::direct(ExprKind::Integer(1), 1)],
                },
                OriginSet::new(origin),
            )
        };
        let program = build::Program {
            stmts: vec![
                Stmt::new(
                    StmtKind::Expr(call("pick", 2, Some(&own))),
                    OriginSet::new(crate::source_map::Origin::direct(2)),
                ),
                Stmt::new(
                    StmtKind::Expr(call("pick", 2, Some(&foreign))),
                    OriginSet::new(crate::source_map::Origin::direct(2)),
                ),
                Stmt::new(
                    StmtKind::Expr(call("other", 5, Some(&own))),
                    OriginSet::new(crate::source_map::Origin::direct(5)),
                ),
            ],
            field_increments: BTreeMap::new(),
            statements: 3,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };
        let source = ClassSourceMethodAstSource {
            program,
            declared_types: None,
            declared_types_cause: None,
            member: own,
            declaring_class: None,
            parameter_names: Vec::new(),
            parameter_slots: Vec::new(),
            complete_code: true,
            has_exception_handlers: false,
            instruction_count: 2,
            instruction_bcis: vec![2, 5],
            instruction_opcodes: Vec::new(),
            call_targets: vec![(2, 0xb8, first_target), (5, 0xb8, second_target)],
            anonymous_constructor_initializer_bci: None,
            generic_call_init: None,
            instance_field_write_evidence: None,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        };
        (
            ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            },
            first,
            second,
        )
    }

    fn budget(ir_items: u64) -> Budget {
        Budget::new(Limits {
            ir_items,
            analysis_steps: 10_000,
            output_bytes: 10_000,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    fn call_names(ast: &ClassSourceMethodAst) -> Vec<(String, u32, Option<PhysicalMethodId>)> {
        let mut names = Vec::new();
        for_each_statement_expression(&ast.projection.program.stmts, &mut |expression| {
            if let ExprKind::Call { name, .. } = &expression.kind {
                names.push((
                    name.clone(),
                    expression.origin.primary().bci(),
                    expression.origin.primary().method().cloned(),
                ));
            }
        });
        names
    }

    #[test]
    fn renames_only_the_proved_calls_and_keeps_every_anchor() {
        let (ast, first, second) = ast();
        let renamed = project_class_source_invoke_aliases(
            &ast,
            &[
                (first, "renamed".to_owned()),
                (second.clone(), "alias$other".to_owned()),
            ],
            &mut budget(10_000),
        )
        .unwrap()
        .expect("a renamed AST");
        let names = call_names(&renamed);
        assert_eq!(names[0], ("renamed".to_owned(), 2, Some(member("run"))));
        // The foreign node at the same BCI and with the same name keeps its text and identity.
        assert_eq!(names[1], ("pick".to_owned(), 2, Some(member("other"))));
        assert_eq!(names[2], ("alias$other".to_owned(), 5, Some(member("run"))));
        // Receiver, arguments and the rest of the run are the same facts.
        let original_names = call_names(&ast);
        assert_eq!(original_names[0].0, "pick");
        for (before, after) in ast
            .projection
            .program
            .stmts
            .iter()
            .zip(&renamed.projection.program.stmts)
        {
            assert_eq!(before.origin, after.origin);
        }
        assert_eq!(renamed.projection.call_targets, ast.projection.call_targets);
        assert_eq!(
            renamed.projection.instruction_bcis,
            ast.projection.instruction_bcis
        );
    }

    fn lambda_candidate(ast: &ClassSourceMethodAst) -> ClassSourceLambdaHelperCandidate {
        let helper = PhysicalMethodId {
            owner: ast.projection.member.owner.clone(),
            name: JvmBytes(b"pick".to_vec()),
            descriptor: JvmBytes(b"(I)V".to_vec()),
        };
        ClassSourceLambdaHelperCandidate {
            member: ast.projection.member.clone(),
            helper,
            helper_owner: JvmBytes(b"sample/Box".to_vec()),
            bootstrap_index: 0,
            implementation_index: 0,
            use_site: 0,
            site_cp: 0,
            implementation_kind: 6,
            projection: std::sync::Arc::new(LambdaHelperProjectionSource {
                program: ast.projection.program.clone(),
                facts: crate::facts::RecoveryFacts::new(crate::facts::MethodFacts::new(
                    "run", "()V", 1,
                )),
                declaration: None,
                declared_types_cause: None,
                member: ast.projection.member.clone(),
            }),
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::candidate(),
        }
    }

    #[test]
    fn candidate_binds_alias_to_its_companion_and_physical_caller_class() {
        let (ast, first, _) = ast();
        let candidate = lambda_candidate(&ast);
        let aliased = candidate
            .project_direct_invoke_aliases(&ast, std::slice::from_ref(&first), &mut budget(10_000))
            .unwrap()
            .expect("candidate's direct call");
        assert_eq!(call_names(&aliased)[0].0, "pick$jarde");

        let wrong_companion = ClassSourceInvokeKey {
            target: target("sample/Box", "other", "(I)V"),
            ..first.clone()
        };
        assert!(
            candidate
                .project_direct_invoke_aliases(&ast, &[wrong_companion], &mut budget(10_000))
                .unwrap()
                .is_none()
        );

        let mut wrong_caller = candidate;
        wrong_caller.member.owner.class_bytes.digest = Digest("different-class".to_owned());
        assert!(
            wrong_caller
                .project_direct_invoke_aliases(&ast, &[first], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn empty_alias_list_returns_the_same_retained_ast() {
        let (ast, _, _) = ast();
        let same = project_class_source_invoke_aliases(&ast, &[], &mut budget(10_000))
            .unwrap()
            .expect("the same AST");
        assert!(std::sync::Arc::ptr_eq(&same.projection, &ast.projection));
    }

    #[test]
    fn wrong_owner_descriptor_opcode_or_overload_is_refused() {
        let (ast, first, _) = ast();
        let other_owner = ClassSourceInvokeKey {
            target: target("sample/Other", "pick", "(I)V"),
            ..first.clone()
        };
        let other_descriptor = ClassSourceInvokeKey {
            target: target("sample/Box", "pick", "(II)V"),
            ..first.clone()
        };
        let other_opcode = ClassSourceInvokeKey {
            opcode: 0xb6,
            ..first.clone()
        };
        // A same-named overload at the same BCI would be two AST matches.
        let mut names = call_names(&ast);
        names.clear();
        let _ = names;
        for key in [other_owner, other_descriptor, other_opcode] {
            assert!(
                project_class_source_invoke_aliases(
                    &ast,
                    &[(key, "renamed".to_owned())],
                    &mut budget(10_000)
                )
                .unwrap()
                .is_none()
            );
        }
        // A second alias on the same physical call is ambiguous.
        assert!(
            project_class_source_invoke_aliases(
                &ast,
                &[
                    (first.clone(), "a".to_owned()),
                    (first.clone(), "b".to_owned())
                ],
                &mut budget(10_000)
            )
            .unwrap()
            .is_none()
        );
        // Renaming a call to the name it already has states no edit.
        assert!(
            project_class_source_invoke_aliases(
                &ast,
                &[(first, "pick".to_owned())],
                &mut budget(10_000)
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn one_unproved_alias_refuses_the_whole_batch() {
        let (ast, first, second) = ast();
        let unmatched = ClassSourceInvokeKey {
            call_bci: 9,
            ..second
        };
        assert!(
            project_class_source_invoke_aliases(
                &ast,
                &[(first, "renamed".to_owned()), (unmatched, "x".to_owned())],
                &mut budget(10_000)
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn budget_stop_is_an_error_not_a_refusal() {
        let (ast, first, _) = ast();
        assert!(matches!(
            project_class_source_invoke_aliases(
                &ast,
                &[(first, "renamed".to_owned())],
                &mut budget(0)
            ),
            Err(StopReason::Budget { .. })
        ));
    }
}

#[cfg(test)]
mod generic_call_ast_projection_tests {
    use super::*;
    use crate::ast::{Expr, ExprKind, Stmt, StmtKind};
    use jarde_reader::budget::{Budget, CancellationToken, Limits};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };
    use std::collections::BTreeMap;

    #[test]
    fn class_source_reference_parameter_spelling_uses_raw_descriptor() {
        for (descriptor, expected) in [
            (JvmBytes::from_unicode("(Lp/𐐀;)V"), Some("p.𐐀")),
            (JvmBytes::from_unicode("([[Lp/𐐀;)V"), Some("p.𐐀[][]")),
            (JvmBytes::from_unicode("([I)V"), Some("int[]")),
            (JvmBytes::from_unicode("(I)V"), None),
            (JvmBytes(b"(Lp/\xed\xa0\x81;)V".to_vec()), None),
            (JvmBytes(b"(Lp/\xed\xa0\x82;)V".to_vec()), None),
        ] {
            assert_eq!(
                class_source_descriptor_reference_parameter(&descriptor.0, 0).as_deref(),
                expected,
            );
            assert_eq!(descriptor_parameter_count(&descriptor.0), Some(1));
            assert_eq!(
                class_source_descriptor_reference_parameter(&descriptor.0, 1),
                None
            );
        }
    }

    fn ast() -> (ClassSourceMethodAst, ClassSourceInvokeKey) {
        let member = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("generic-call-report-test".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("generic-call-report-test".to_owned()),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"relay".to_vec()),
            descriptor: JvmBytes(b"(Ljava/lang/Number;)Ljava/lang/Object;".to_vec()),
        };
        let target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Virtual,
            "sample/Box",
            "pick",
            "(Ljava/lang/Number;Ljava/lang/Number;)Ljava/lang/Object;",
            false,
        );
        let key = ClassSourceInvokeKey {
            call_bci: 3,
            opcode: 0xb6,
            target: target.clone(),
        };
        let argument = Expr::direct(ExprKind::Local("value".to_owned()), 2)
            .presenting(Type::Reference("java.lang.Object".to_owned()));
        let call = Expr::direct(
            ExprKind::Call {
                receiver: Some(Box::new(Expr::direct(
                    ExprKind::Local("this".to_owned()),
                    1,
                ))),
                name: "pick".to_owned(),
                args: vec![argument.clone(), argument],
            },
            3,
        );
        let program = build::Program {
            stmts: vec![Stmt::new(
                StmtKind::Return { value: Some(call) },
                OriginSet::new(crate::source_map::Origin::direct(3)),
            )],
            field_increments: BTreeMap::new(),
            statements: 1,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };
        let source = ClassSourceMethodAstSource {
            program,
            declared_types: None,
            declared_types_cause: None,
            member,
            declaring_class: Some(crate::facts::DeclaringClass::new(
                "sample.Box".replace('.', "/"),
                0x20,
            )),
            parameter_names: vec![Some("value".to_owned())],
            parameter_slots: vec![1],
            complete_code: true,
            has_exception_handlers: false,
            instruction_count: 1,
            instruction_bcis: vec![3],
            instruction_opcodes: vec![(3, 0xb6)],
            call_targets: vec![(3, 0xb6, target)],
            anonymous_constructor_initializer_bci: None,
            generic_call_init: None,
            instance_field_write_evidence: None,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        };
        (
            ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            },
            key,
        )
    }

    fn two_site_ast() -> (ClassSourceMethodAst, Vec<ClassSourceInvokeKey>) {
        let (ast, first) = ast();
        let mut source = (*ast.projection).clone();
        let second_target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Virtual,
            "sample/Box",
            "other",
            "(Ljava/lang/Number;Ljava/lang/Number;)Ljava/lang/Object;",
            false,
        );
        let second = ClassSourceInvokeKey {
            call_bci: 5,
            opcode: 0xb6,
            target: second_target.clone(),
        };
        let argument = Expr::direct(ExprKind::Local("value".to_owned()), 4)
            .presenting(Type::Reference("java.lang.Object".to_owned()));
        let call = Expr::direct(
            ExprKind::Call {
                receiver: Some(Box::new(Expr::direct(
                    ExprKind::Local("this".to_owned()),
                    4,
                ))),
                name: "other".to_owned(),
                args: vec![argument.clone(), argument],
            },
            5,
        );
        source.program.stmts.push(Stmt::new(
            StmtKind::Expr(call),
            OriginSet::new(crate::source_map::Origin::direct(5)),
        ));
        source.instruction_count = 2;
        source.instruction_bcis = vec![3, 5];
        source.call_targets.push((5, 0xb6, second_target));
        (
            ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            },
            vec![first, second],
        )
    }

    fn object_presentation_wrapper_ast(
        physical_cast: bool,
    ) -> (
        ClassSourceMethodAst,
        ClassSourceInvokeKey,
        ClassSourceInvokeKey,
    ) {
        let member = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("generic-call-wrapper-test".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("generic-call-wrapper-test".to_owned()),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"relay".to_vec()),
            descriptor: JvmBytes(b"()Ljava/lang/Object;".to_vec()),
        };
        let producer_target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Static,
            "sample/Box",
            "first",
            "()Ljava/lang/Object;",
            false,
        );
        let consumer_target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Static,
            "sample/Box",
            "consume",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
            false,
        );
        let producer_key = ClassSourceInvokeKey {
            call_bci: 2,
            opcode: 0xb8,
            target: producer_target.clone(),
        };
        let consumer_bci = if physical_cast { 4 } else { 3 };
        let consumer_key = ClassSourceInvokeKey {
            call_bci: consumer_bci,
            opcode: 0xb8,
            target: consumer_target.clone(),
        };
        let child = Expr::direct(
            ExprKind::Call {
                receiver: None,
                name: "first".to_owned(),
                args: Vec::new(),
            },
            2,
        )
        .presenting(Type::Reference("java.lang.Object".to_owned()));
        let argument = if physical_cast {
            Expr::direct(
                ExprKind::Cast {
                    ty: Type::Reference("java.lang.Object".to_owned()),
                    value: Box::new(child.clone()),
                    source_type_name: None,
                },
                3,
            )
        } else {
            Expr::new(
                ExprKind::Cast {
                    ty: Type::Reference("java.lang.Object".to_owned()),
                    value: Box::new(child.clone()),
                    source_type_name: None,
                },
                OriginSet::new(crate::source_map::Origin::direct(2))
                    .plus_derived(crate::source_map::Origin::derived(consumer_bci)),
            )
        };
        let outer = Expr::direct(
            ExprKind::Call {
                receiver: None,
                name: "consume".to_owned(),
                args: vec![argument],
            },
            consumer_bci,
        );
        let program = build::Program {
            stmts: vec![Stmt::new(
                StmtKind::Return { value: Some(outer) },
                OriginSet::new(crate::source_map::Origin::direct(consumer_bci)),
            )],
            field_increments: std::collections::BTreeMap::new(),
            statements: 1,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };
        let mut call_targets = vec![
            (2, 0xb8, producer_target),
            (consumer_bci, 0xb8, consumer_target),
        ];
        call_targets.sort_by_key(|(bci, _, _)| *bci);
        let instruction_bcis = if physical_cast {
            vec![2, 3, consumer_bci]
        } else {
            vec![2, consumer_bci]
        };
        let source = ClassSourceMethodAstSource {
            program,
            declared_types: None,
            declared_types_cause: None,
            member,
            declaring_class: Some(crate::facts::DeclaringClass::new(
                "sample.Box".replace('.', "/"),
                0x20,
            )),
            parameter_names: Vec::new(),
            parameter_slots: Vec::new(),
            complete_code: true,
            has_exception_handlers: false,
            instruction_count: instruction_bcis.len(),
            instruction_opcodes: instruction_bcis
                .iter()
                .map(|bci| {
                    (
                        *bci,
                        if physical_cast && *bci == 3 {
                            0xc0
                        } else {
                            0xb8
                        },
                    )
                })
                .collect(),
            instruction_bcis,
            call_targets,
            anonymous_constructor_initializer_bci: None,
            generic_call_init: None,
            instance_field_write_evidence: None,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        };
        (
            ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            },
            producer_key,
            consumer_key,
        )
    }

    fn fresh_budget() -> Budget {
        Budget::new(Limits {
            ir_items: 1000,
            analysis_steps: 1000,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    #[test]
    fn exact_object_presentation_wrapper_is_reported_transparent_and_removed_with_casts() {
        let (ast, producer, consumer) = object_presentation_wrapper_ast(false);
        let mut budget = fresh_budget();
        let sites =
            class_source_invoke_ast_sites(&ast, std::slice::from_ref(&consumer), &mut budget)
                .unwrap()
                .unwrap();
        let wrapper = sites[0].arguments[0]
            .presentation_wrapper
            .as_ref()
            .expect("descriptor-erasure wrapper is explicit in the AST facts");
        assert_eq!(wrapper.ty, Type::Reference("java.lang.Object".to_owned()));
        assert_eq!(wrapper.child.primary.bci, producer.call_bci);
        assert_eq!(
            sites[0].arguments[0].primary.method.as_ref(),
            Some(&ast.projection.member)
        );
        assert_eq!(
            wrapper.child.primary.method.as_ref(),
            Some(&ast.projection.member)
        );
        assert!(matches!(
            &wrapper.child.shape,
            ClassSourceAstExpressionShape::Call { .. }
        ));

        let uses = class_source_invoke_result_uses(&ast, &producer, &[], &mut budget)
            .unwrap()
            .unwrap();
        assert!(uses.iter().any(|use_site| {
            use_site.kind
                == ClassSourceInvokeResultUseKind::DirectCallArgument {
                    consumer: Some(consumer.clone()),
                    argument_index: 0,
                }
                && use_site.expression.primary.bci == producer.call_bci
        }));

        let projected = project_class_source_invoke_argument_edits(
            &ast,
            &[ClassSourceInvokeArgumentPresentationCast {
                call_bci: consumer.call_bci,
                opcode: consumer.opcode,
                target: consumer.target.clone(),
                argument_index: 0,
            }],
            &[ClassSourceInvokeArgumentCast {
                call_bci: consumer.call_bci,
                opcode: consumer.opcode,
                target: consumer.target.clone(),
                argument_index: 0,
                ty: Type::Reference("java.lang.Number".to_owned()),
            }],
            &mut budget,
        )
        .unwrap()
        .unwrap();
        let StmtKind::Return { value: Some(call) } = &projected.projection.program.stmts[0].kind
        else {
            panic!("wrapper is removed before the approved upcast is applied")
        };
        let ExprKind::Call { args, .. } = &call.kind else {
            panic!("the projected consumer remains a call")
        };
        let [argument] = args.as_slice() else {
            panic!("the consumer has one argument")
        };
        let ExprKind::Cast {
            ty,
            value,
            source_type_name: None,
        } = &argument.kind
        else {
            panic!("the approved source upcast remains")
        };
        assert_eq!(ty, &Type::Reference("java.lang.Number".to_owned()));
        assert!(matches!(&value.kind, ExprKind::Call { .. }));
        assert_eq!(value.origin.primary().bci(), producer.call_bci);
    }

    fn local_presentation_wrapper_ast() -> (
        ClassSourceMethodAst,
        ClassSourceInvokeKey,
        ClassSourceInvokeKey,
    ) {
        let (ast, producer, consumer) = object_presentation_wrapper_ast(false);
        let mut source = (*ast.projection).clone();
        let StmtKind::Return {
            value:
                Some(Expr {
                    kind: ExprKind::Call { args, .. },
                    ..
                }),
        } = &mut source.program.stmts[0].kind
        else {
            panic!("fixture returns the consumer call")
        };
        let ExprKind::Cast { value, .. } = &mut args[0].kind else {
            panic!("fixture argument is source-presentation cast")
        };
        let child_origin = value.origin.clone();
        let child_presented = value.presented.clone();
        **value = Expr {
            kind: ExprKind::Local("value".to_owned()),
            origin: child_origin,
            presented: child_presented,
            declared_type: None,
            declared_call: false,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::Expr),
        };
        (
            ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            },
            producer,
            consumer,
        )
    }

    fn presentation_removal(
        key: &ClassSourceInvokeKey,
        argument_index: usize,
    ) -> ClassSourceInvokeArgumentPresentationCast {
        ClassSourceInvokeArgumentPresentationCast {
            call_bci: key.call_bci,
            opcode: key.opcode,
            target: key.target.clone(),
            argument_index,
        }
    }

    fn assert_removal_refused_without_mutating_ast(
        ast: &ClassSourceMethodAst,
        removals: &[ClassSourceInvokeArgumentPresentationCast],
        label: &str,
    ) {
        let before = ast.clone();
        let mut budget = fresh_budget();
        assert!(
            project_class_source_invoke_argument_edits(ast, removals, &[], &mut budget)
                .unwrap()
                .is_none(),
            "{label} must independently refuse the local wrapper edit"
        );
        assert_eq!(
            ast, &before,
            "{label} leaves the retained source AST unchanged"
        );
    }

    #[test]
    fn exact_local_object_presentation_wrapper_is_reported_and_removed() {
        let (ast, producer, consumer) = local_presentation_wrapper_ast();
        let before = ast.clone();
        let mut budget = fresh_budget();
        let sites =
            class_source_invoke_ast_sites(&ast, std::slice::from_ref(&consumer), &mut budget)
                .unwrap()
                .unwrap();
        let wrapper = sites[0].arguments[0]
            .presentation_wrapper
            .as_ref()
            .expect("the exact descriptor-erasure wrapper around a local is reported");
        assert_eq!(wrapper.ty, Type::Reference("java.lang.Object".to_owned()));
        assert_eq!(wrapper.child.shape, ClassSourceAstExpressionShape::Local);
        assert_eq!(wrapper.child.direct_local_name.as_deref(), Some("value"));
        assert_eq!(wrapper.child.primary.bci, producer.call_bci);
        assert_eq!(wrapper.child.primary, sites[0].arguments[0].primary);
        assert_eq!(
            wrapper.child.derived,
            sites[0].arguments[0].derived[..wrapper.child.derived.len()]
        );
        assert_eq!(
            sites[0].arguments[0]
                .derived
                .last()
                .map(|anchor| anchor.bci),
            Some(consumer.call_bci)
        );

        let projected = project_class_source_invoke_argument_edits(
            &ast,
            &[presentation_removal(&consumer, 0)],
            &[],
            &mut budget,
        )
        .unwrap()
        .expect("the one exact local wrapper edit applies atomically");
        let StmtKind::Return { value: Some(call) } = &projected.projection.program.stmts[0].kind
        else {
            panic!("the consumer remains a return value")
        };
        let ExprKind::Call { args, .. } = &call.kind else {
            panic!("the consumer remains a call")
        };
        let [argument] = args.as_slice() else {
            panic!("the consumer has one argument")
        };
        assert!(matches!(&argument.kind, ExprKind::Local(name) if name == "value"));
        assert_eq!(argument.origin.primary().bci(), producer.call_bci);
        assert_eq!(
            ast, before,
            "projection returns a clone and keeps the input AST intact"
        );
    }

    #[test]
    fn local_wrapper_removal_rejects_wrong_identity_duplicates_and_physical_checkcasts() {
        let (ast, _, consumer) = local_presentation_wrapper_ast();

        let mut wrong_method = (*ast.projection).clone();
        let mut foreign = wrong_method.member.clone();
        foreign.name = JvmBytes(b"foreign".to_vec());
        let foreign_child_origin =
            OriginSet::new(crate::source_map::Origin::direct(2).in_method(&foreign));
        let foreign_wrapper_origin = foreign_child_origin
            .clone()
            .plus_derived(crate::source_map::Origin::derived(consumer.call_bci));
        let StmtKind::Return {
            value:
                Some(Expr {
                    kind: ExprKind::Call { args, .. },
                    ..
                }),
        } = &mut wrong_method.program.stmts[0].kind
        else {
            panic!("fixture returns the consumer call")
        };
        let ExprKind::Cast { value, .. } = &mut args[0].kind else {
            panic!("fixture argument remains a wrapper cast")
        };
        value.origin = foreign_child_origin;
        args[0].origin = foreign_wrapper_origin;
        let wrong_method = ClassSourceMethodAst {
            projection: std::sync::Arc::new(wrong_method),
        };
        assert_removal_refused_without_mutating_ast(
            &wrong_method,
            &[presentation_removal(&consumer, 0)],
            "foreign method origin",
        );

        let wrong_bci = {
            let mut edit = presentation_removal(&consumer, 0);
            edit.call_bci += 1;
            edit
        };
        assert_removal_refused_without_mutating_ast(&ast, &[wrong_bci], "wrong call BCI");

        let wrong_opcode = {
            let mut edit = presentation_removal(&consumer, 0);
            edit.opcode = 0xb6;
            edit
        };
        assert_removal_refused_without_mutating_ast(&ast, &[wrong_opcode], "wrong opcode");

        let wrong_target = {
            let mut edit = presentation_removal(&consumer, 0);
            edit.target = crate::facts::CallTarget::new(
                crate::facts::InvokeKind::Static,
                "sample/Box",
                "different",
                "(Ljava/lang/Object;)Ljava/lang/Object;",
                false,
            );
            edit
        };
        assert_removal_refused_without_mutating_ast(&ast, &[wrong_target], "wrong target");

        assert_removal_refused_without_mutating_ast(
            &ast,
            &[presentation_removal(&consumer, 1)],
            "wrong argument index",
        );
        let duplicate = presentation_removal(&consumer, 0);
        assert_removal_refused_without_mutating_ast(
            &ast,
            &[duplicate.clone(), duplicate],
            "duplicate removal",
        );

        let (physical_ast, _, physical_consumer) = object_presentation_wrapper_ast(true);
        let physical_before = physical_ast.clone();
        let mut budget = fresh_budget();
        assert!(
            class_source_invoke_ast_sites(
                &physical_ast,
                std::slice::from_ref(&physical_consumer),
                &mut budget,
            )
            .unwrap()
            .unwrap()[0]
                .arguments[0]
                .presentation_wrapper
                .is_none()
        );
        assert_removal_refused_without_mutating_ast(
            &physical_ast,
            &[presentation_removal(&physical_consumer, 0)],
            "physical checkcast",
        );
        assert_eq!(physical_ast, physical_before);
    }

    #[test]
    fn null_object_wrapper_is_reported_but_physical_checkcast_is_not_removable() {
        let (ast, _, consumer) = object_presentation_wrapper_ast(false);
        let mut source = (*ast.projection).clone();
        let StmtKind::Return {
            value:
                Some(Expr {
                    kind: ExprKind::Call { args, .. },
                    ..
                }),
        } = &mut source.program.stmts[0].kind
        else {
            panic!("fixture returns the consumer call")
        };
        let ExprKind::Cast { value, .. } = &mut args[0].kind else {
            panic!("fixture argument is source-presentation cast")
        };
        **value = Expr::direct(ExprKind::Null, 2);
        let null_ast = ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        };
        let mut budget = fresh_budget();
        let sites =
            class_source_invoke_ast_sites(&null_ast, std::slice::from_ref(&consumer), &mut budget)
                .unwrap()
                .unwrap();
        let child = &sites[0].arguments[0]
            .presentation_wrapper
            .as_ref()
            .expect("null target type wrapper is recognized")
            .child;
        assert!(child.null_literal);
        assert_eq!(child.presented_type, None);

        let (physical_ast, physical_producer, physical_consumer) =
            object_presentation_wrapper_ast(true);
        let mut physical_budget = fresh_budget();
        let physical_sites = class_source_invoke_ast_sites(
            &physical_ast,
            std::slice::from_ref(&physical_consumer),
            &mut physical_budget,
        )
        .unwrap()
        .unwrap();
        assert!(
            physical_sites[0].arguments[0]
                .presentation_wrapper
                .is_none()
        );
        let physical_uses = class_source_invoke_result_uses(
            &physical_ast,
            &physical_producer,
            &[],
            &mut physical_budget,
        )
        .unwrap()
        .unwrap();
        assert!(physical_uses.iter().any(|use_site| {
            use_site.kind == ClassSourceInvokeResultUseKind::Other { consumer_bci: 3 }
        }));
        assert!(
            project_class_source_invoke_argument_edits(
                &physical_ast,
                &[ClassSourceInvokeArgumentPresentationCast {
                    call_bci: physical_consumer.call_bci,
                    opcode: physical_consumer.opcode,
                    target: physical_consumer.target,
                    argument_index: 0,
                }],
                &[],
                &mut physical_budget,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn reference_wrapper_tracks_number_and_object_array_descriptors() {
        for (source_type, descriptor_type) in [
            ("java.lang.Number", "Ljava/lang/Number;"),
            ("java.lang.Object[]", "[Ljava/lang/Object;"),
        ] {
            let (ast, _, mut consumer) = object_presentation_wrapper_ast(false);
            let mut source = (*ast.projection).clone();
            let producer_descriptor = format!("(){descriptor_type}");
            let consumer_descriptor = format!("({descriptor_type})Ljava/lang/Object;");
            let producer_target = crate::facts::CallTarget::new(
                crate::facts::InvokeKind::Static,
                "sample/Box",
                "first",
                producer_descriptor,
                false,
            );
            let consumer_target = crate::facts::CallTarget::new(
                crate::facts::InvokeKind::Static,
                "sample/Box",
                "consume",
                consumer_descriptor,
                false,
            );
            source.call_targets[0].2 = producer_target.clone();
            source.call_targets[1].2 = consumer_target.clone();
            consumer.target = consumer_target;
            let StmtKind::Return {
                value:
                    Some(Expr {
                        kind: ExprKind::Call { args, .. },
                        ..
                    }),
            } = &mut source.program.stmts[0].kind
            else {
                panic!("fixture returns the consumer call")
            };
            let argument = &mut args[0];
            let ExprKind::Cast {
                ty,
                value,
                source_type_name: None,
            } = &mut argument.kind
            else {
                panic!("fixture argument is source-presentation cast")
            };
            let source_type = Type::Reference(source_type.to_owned());
            *ty = source_type.clone();
            argument.presented = Some(source_type.clone());
            value.presented = Some(source_type);
            let typed_ast = ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            };
            let mut budget = fresh_budget();
            let sites = class_source_invoke_ast_sites(
                &typed_ast,
                std::slice::from_ref(&consumer),
                &mut budget,
            )
            .unwrap()
            .unwrap();
            assert!(sites[0].arguments[0].presentation_wrapper.is_some());
            let projected = project_class_source_invoke_argument_edits(
                &typed_ast,
                &[ClassSourceInvokeArgumentPresentationCast {
                    call_bci: consumer.call_bci,
                    opcode: consumer.opcode,
                    target: consumer.target.clone(),
                    argument_index: 0,
                }],
                &[],
                &mut budget,
            )
            .unwrap()
            .unwrap();
            let StmtKind::Return { value: Some(call) } =
                &projected.projection.program.stmts[0].kind
            else {
                panic!("only the presentation wrapper is removed")
            };
            let ExprKind::Call { args, .. } = &call.kind else {
                panic!("the projected consumer remains a call")
            };
            let [argument] = args.as_slice() else {
                panic!("the consumer has one argument")
            };
            assert!(matches!(&argument.kind, ExprKind::Call { .. }));
        }
    }

    #[test]
    fn presentation_wrapper_projection_propagates_budget_and_cancellation() {
        let (ast, _, consumer) = object_presentation_wrapper_ast(false);
        let removal = [ClassSourceInvokeArgumentPresentationCast {
            call_bci: consumer.call_bci,
            opcode: consumer.opcode,
            target: consumer.target,
            argument_index: 0,
        }];
        let limits = Limits {
            ir_items: 0,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        };
        let mut budget = Budget::new(limits);
        assert!(matches!(
            project_class_source_invoke_argument_edits(&ast, &removal, &[], &mut budget),
            Err(crate::stop::StopReason::Budget { .. })
        ));

        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let mut budget = Budget::with_cancellation_token(
            Limits {
                ir_items: 1000,
                analysis_steps: 1000,
                elapsed_millis: u64::MAX,
                ..Limits::default()
            },
            cancellation,
        );
        assert!(matches!(
            project_class_source_invoke_argument_edits(&ast, &removal, &[], &mut budget),
            Err(crate::stop::StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn exact_site_and_source_cast_preserve_the_child_anchor_and_presentation() {
        let (ast, key) = ast();
        let mut budget = fresh_budget();
        let sites = class_source_invoke_ast_sites(&ast, std::slice::from_ref(&key), &mut budget)
            .unwrap()
            .unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].caller, ast.projection.member);
        assert_eq!(
            sites[0].arguments[0].presented_type,
            Some(Type::Reference("java.lang.Object".to_owned()))
        );

        let original = match &ast.projection.program.stmts[0].kind {
            StmtKind::Return {
                value:
                    Some(Expr {
                        kind: ExprKind::Call { args, .. },
                        ..
                    }),
            } => args[0].clone(),
            _ => panic!("fixture call is the return value"),
        };
        let projected = project_class_source_invoke_argument_casts(
            &ast,
            &[
                ClassSourceInvokeArgumentCast {
                    call_bci: key.call_bci,
                    opcode: key.opcode,
                    target: key.target.clone(),
                    argument_index: 0,
                    ty: Type::Reference("java.lang.Number".to_owned()),
                },
                ClassSourceInvokeArgumentCast {
                    call_bci: key.call_bci,
                    opcode: key.opcode,
                    target: key.target.clone(),
                    argument_index: 1,
                    ty: Type::Reference("java.lang.Comparable".to_owned()),
                },
            ],
            &mut budget,
        )
        .unwrap()
        .unwrap();
        let ExprKind::Call { args, .. } = (match &projected.projection.program.stmts[0].kind {
            StmtKind::Return { value: Some(value) } => &value.kind,
            _ => panic!("projected call remains the return value"),
        }) else {
            panic!("call node remains a call")
        };
        let ExprKind::Cast {
            ty,
            value,
            source_type_name: None,
        } = &args[0].kind
        else {
            panic!("source upcast is projected around the argument")
        };
        assert_eq!(ty, &Type::Reference("java.lang.Number".to_owned()));
        assert_eq!(
            args[0].presented,
            Some(Type::Reference("java.lang.Number".to_owned()))
        );
        assert_eq!(value.as_ref(), &original);
        assert_eq!(value.origin, original.origin);
        assert_eq!(value.presented, original.presented);
        assert!(matches!(
            &args[1].kind,
            ExprKind::Cast { ty: Type::Reference(name), .. } if name == "java.lang.Comparable"
        ));
    }

    #[test]
    fn cast_mutation_skips_a_foreign_method_node_with_the_same_bci_and_name() {
        let (ast, key) = ast();
        let mut source = (*ast.projection).clone();
        let foreign = PhysicalMethodId {
            name: JvmBytes(b"other".to_vec()),
            ..source.member.clone()
        };
        let call = Expr::new(
            ExprKind::Call {
                receiver: Some(Box::new(Expr::direct(
                    ExprKind::Local("this".to_owned()),
                    1,
                ))),
                name: "pick".to_owned(),
                args: vec![Expr::direct(ExprKind::Local("value".to_owned()), 2)],
            },
            OriginSet::new(crate::source_map::Origin::direct(3).in_method(&foreign)),
        );
        source.program.stmts.push(Stmt::new(
            StmtKind::Expr(call),
            OriginSet::new(crate::source_map::Origin::direct(8)),
        ));
        source.instruction_count = 2;
        source.instruction_bcis.push(8);
        let ast = ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        };
        let mut budget = fresh_budget();
        let projected = project_class_source_invoke_argument_casts(
            &ast,
            &[ClassSourceInvokeArgumentCast {
                call_bci: key.call_bci,
                opcode: key.opcode,
                target: key.target,
                argument_index: 0,
                ty: Type::Reference("java.lang.Number".to_owned()),
            }],
            &mut budget,
        )
        .unwrap()
        .unwrap();
        let StmtKind::Expr(Expr {
            kind: ExprKind::Call { args, .. },
            ..
        }) = &projected.projection.program.stmts[1].kind
        else {
            panic!("foreign node remains in the AST")
        };
        assert!(matches!(&args[0].kind, ExprKind::Local(_)));
    }

    #[test]
    fn body_consumers_report_actual_returns_and_catch_scope_or_refuse_unknown_statements() {
        let (ast, _) = ast();
        let mut source = (*ast.projection).clone();
        let mut body = std::mem::take(&mut source.program.stmts);
        body.push(Stmt::new(
            StmtKind::FieldAssign {
                receiver: Some(Expr::direct(ExprKind::Local("this".to_owned()), 6)),
                name: "result".to_owned(),
                op: crate::ast::AssignOp::Assign,
                value: Expr::direct(ExprKind::Null, 6),
            },
            OriginSet::new(crate::source_map::Origin::direct(6)),
        ));
        source.program.stmts = vec![Stmt::new(
            StmtKind::Try {
                resources: Vec::new(),
                catches: vec![crate::ast::CatchClause {
                    ty: "java.lang.Exception".to_owned(),
                    name: "value".to_owned(),
                    body,
                }],
                body: Vec::new(),
                finally_body: None,
            },
            OriginSet::new(crate::source_map::Origin::direct(7)),
        )];
        source.instruction_count = 3;
        source.instruction_bcis.extend([6, 7]);
        let caught = ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        };
        let mut budget = fresh_budget();
        let facts = class_source_method_body_consumers(&caught, &mut budget)
            .unwrap()
            .unwrap();
        assert_eq!(facts.returns.len(), 1);
        assert_eq!(facts.returns[0].catch_scopes.len(), 1);
        assert_eq!(facts.returns[0].catch_scopes[0].try_bci, 7);
        assert_eq!(facts.returns[0].catch_scopes[0].local_name, "value");
        assert!(matches!(
            facts.returns[0].expression.shape,
            ClassSourceAstExpressionShape::Call { .. }
        ));
        assert_eq!(facts.field_writes.len(), 1);
        assert_eq!(facts.field_writes[0].name, "result");
        assert_eq!(facts.field_writes[0].op, crate::ast::AssignOp::Assign);
        assert_eq!(facts.field_writes[0].catch_scopes[0].local_name, "value");
        assert!(facts.field_writes[0].value.null_literal);

        let mut unsupported = (*ast.projection).clone();
        unsupported.program.stmts.push(Stmt::new(
            StmtKind::Assign {
                name: "other".to_owned(),
                value: Expr::direct(ExprKind::Integer(1), 9),
            },
            OriginSet::new(crate::source_map::Origin::direct(9)),
        ));
        unsupported.instruction_count = 2;
        unsupported.instruction_bcis.push(9);
        let unsupported = ClassSourceMethodAst {
            projection: std::sync::Arc::new(unsupported),
        };
        let mut unsupported_budget = fresh_budget();
        assert!(
            class_source_method_body_consumers(&unsupported, &mut unsupported_budget)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn body_consumers_capture_only_exact_invocation_statements_and_their_catch_scope() {
        fn call_statement_source(caught: bool) -> ClassSourceMethodAst {
            let (ast, _) = ast();
            let mut source = (*ast.projection).clone();
            let statement = source.program.stmts.pop().expect("call return exists");
            let StmtKind::Return { value: Some(call) } = statement.kind else {
                panic!("fixture starts with a call return")
            };
            let invocation = Stmt::new(
                StmtKind::Expr(call),
                OriginSet::new(crate::source_map::Origin::direct(3)),
            );
            source.program.stmts = if caught {
                source.instruction_count = 2;
                source.instruction_bcis.push(4);
                vec![Stmt::new(
                    StmtKind::Try {
                        resources: Vec::new(),
                        catches: vec![crate::ast::CatchClause {
                            ty: "java.lang.RuntimeException".to_owned(),
                            name: "shadow".to_owned(),
                            body: vec![invocation],
                        }],
                        body: Vec::new(),
                        finally_body: None,
                    },
                    OriginSet::new(crate::source_map::Origin::direct(4)),
                )]
            } else {
                vec![invocation]
            };
            ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            }
        }

        let direct = call_statement_source(false);
        let mut budget = fresh_budget();
        let facts = class_source_method_body_consumers(&direct, &mut budget)
            .unwrap()
            .unwrap();
        assert_eq!(facts.invocation_statements.len(), 1);
        assert_eq!(facts.invocation_statements[0].bci, 3);
        assert!(facts.invocation_statements[0].catch_scopes.is_empty());
        assert!(matches!(
            &facts.invocation_statements[0].expression.shape,
            ClassSourceAstExpressionShape::Call {
                name,
                argument_count: 2
            } if name == "pick"
        ));

        let caught = call_statement_source(true);
        let mut caught_budget = fresh_budget();
        let facts = class_source_method_body_consumers(&caught, &mut caught_budget)
            .unwrap()
            .unwrap();
        assert_eq!(facts.invocation_statements.len(), 1);
        assert_eq!(facts.invocation_statements[0].catch_scopes.len(), 1);
        assert_eq!(facts.invocation_statements[0].catch_scopes[0].try_bci, 4);
        assert_eq!(
            facts.invocation_statements[0].catch_scopes[0].local_name,
            "shadow"
        );

        let mut mismatched = (*direct.projection).clone();
        mismatched.call_targets[0].2 = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Virtual,
            "sample/Box",
            "other",
            "(Ljava/lang/Number;Ljava/lang/Number;)Ljava/lang/Object;",
            false,
        );
        let mismatched = ClassSourceMethodAst {
            projection: std::sync::Arc::new(mismatched),
        };
        let mut mismatch_budget = fresh_budget();
        assert!(
            class_source_method_body_consumers(&mismatched, &mut mismatch_budget)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn body_consumers_capture_if_return_and_throw_expression_shapes() {
        let (ast, _) = ast();
        let mut source = (*ast.projection).clone();
        source.program.stmts = vec![
            Stmt::new(
                StmtKind::ConstructorCall {
                    target: crate::ast::ConstructorTarget::Super,
                    args: Vec::new(),
                },
                OriginSet::new(crate::source_map::Origin::direct(1)),
            ),
            Stmt::new(
                StmtKind::If {
                    cond: Expr::direct(
                        ExprKind::Not {
                            value: Box::new(
                                Expr::direct(ExprKind::Local("fail".to_owned()), 2)
                                    .presenting(Type::Boolean),
                            ),
                        },
                        2,
                    ),
                    then_body: vec![Stmt::new(
                        StmtKind::Return {
                            value: Some(
                                Expr::direct(ExprKind::Local("value".to_owned()), 4)
                                    .presenting(Type::Reference("java.lang.Object".to_owned())),
                            ),
                        },
                        OriginSet::new(crate::source_map::Origin::direct(4)),
                    )],
                    else_body: vec![Stmt::new(
                        StmtKind::Throw {
                            value: Expr::direct(
                                ExprKind::New {
                                    ty: "java.lang.RuntimeException".to_owned(),
                                    qualifier: None,
                                    member_name: None,
                                    diamond: false,
                                    args: Vec::new(),
                                },
                                5,
                            ),
                        },
                        OriginSet::new(crate::source_map::Origin::direct(5)),
                    )],
                },
                OriginSet::new(crate::source_map::Origin::direct(2)),
            ),
        ];
        source.instruction_count = 5;
        source.instruction_bcis = vec![1, 2, 3, 4, 5];
        let ast = ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        };
        let mut budget = fresh_budget();
        let facts = class_source_method_body_consumers(&ast, &mut budget)
            .unwrap()
            .unwrap();
        assert_eq!(facts.conditions.len(), 1);
        assert!(matches!(
            &facts.conditions[0].expression.shape,
            ClassSourceAstExpressionShape::BooleanNotLocal { local_name, presented_type: Some(Type::Boolean), .. }
                if local_name == "fail"
        ));
        assert_eq!(facts.returns.len(), 1);
        assert_eq!(
            facts.returns[0].expression.direct_local_name.as_deref(),
            Some("value")
        );
        assert_eq!(facts.throws.len(), 1);
        assert!(matches!(
            &facts.throws[0].expression.shape,
            ClassSourceAstExpressionShape::New { ty, argument_count: 0, qualified: false }
                if ty == "java.lang.RuntimeException"
        ));
        assert_eq!(facts.constructor_calls.len(), 1);
        assert_eq!(facts.constructor_calls[0].bci, 1);
        assert_eq!(
            facts.constructor_calls[0].target,
            crate::ast::ConstructorTarget::Super
        );
        assert!(facts.constructor_calls[0].arguments.is_empty());
    }

    #[test]
    fn body_consumers_refuse_resource_finally_and_propagate_budget_and_cancel() {
        let (ast, _) = ast();
        for (resources, finally_body) in [
            (
                vec![crate::ast::ResourceDecl {
                    ty: Type::Reference("java.lang.AutoCloseable".to_owned()),
                    name: "resource".to_owned(),
                    value: Expr::direct(ExprKind::Null, 8),
                }],
                None,
            ),
            (Vec::new(), Some(Vec::new())),
        ] {
            let mut source = (*ast.projection).clone();
            let body = std::mem::take(&mut source.program.stmts);
            source.program.stmts = vec![Stmt::new(
                StmtKind::Try {
                    resources,
                    catches: Vec::new(),
                    body,
                    finally_body,
                },
                OriginSet::new(crate::source_map::Origin::direct(7)),
            )];
            source.instruction_count = 2;
            source.instruction_bcis.push(7);
            let ast = ClassSourceMethodAst {
                projection: std::sync::Arc::new(source),
            };
            let mut budget = fresh_budget();
            assert!(
                class_source_method_body_consumers(&ast, &mut budget)
                    .unwrap()
                    .is_none()
            );
        }

        let mut exhausted = Budget::new(Limits {
            ir_items: 0,
            analysis_steps: 0,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            class_source_method_body_consumers(&ast, &mut exhausted),
            Err(crate::stop::StopReason::Budget { .. })
        ));
        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(Limits::default(), token);
        assert!(matches!(
            class_source_method_body_consumers(&ast, &mut cancelled),
            Err(crate::stop::StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn result_use_is_return_and_wrong_or_ambiguous_site_keys_refuse() {
        let (ast, key) = ast();
        let mut budget = fresh_budget();
        let uses = class_source_invoke_result_uses(&ast, &key, &[], &mut budget)
            .unwrap()
            .unwrap();
        assert_eq!(uses.len(), 1);
        assert!(matches!(
            uses[0].kind,
            ClassSourceInvokeResultUseKind::DirectReturn { consumer_bci: 3 }
        ));

        let mut caught = (*ast.projection).clone();
        let nested_return = std::mem::take(&mut caught.program.stmts);
        caught.program.stmts = vec![Stmt::new(
            StmtKind::Try {
                resources: Vec::new(),
                catches: vec![crate::ast::CatchClause {
                    ty: "java.lang.Exception".to_owned(),
                    name: "error".to_owned(),
                    body: nested_return,
                }],
                body: Vec::new(),
                finally_body: None,
            },
            OriginSet::new(crate::source_map::Origin::direct(7)),
        )];
        caught.instruction_count = 2;
        caught.instruction_bcis.push(7);
        let caught = ClassSourceMethodAst {
            projection: std::sync::Arc::new(caught),
        };
        let mut caught_budget = fresh_budget();
        let caught_uses = class_source_invoke_result_uses(&caught, &key, &[], &mut caught_budget)
            .unwrap()
            .unwrap();
        assert!(matches!(
            caught_uses[0].kind,
            ClassSourceInvokeResultUseKind::DirectReturn { consumer_bci: 3 }
        ));

        let mut wrong = key.clone();
        wrong.opcode = 0xb8;
        assert!(
            class_source_invoke_ast_sites(&ast, &[wrong], &mut budget)
                .unwrap()
                .is_none()
        );
        assert!(
            class_source_invoke_ast_sites(&ast, &[key.clone(), key], &mut budget)
                .unwrap()
                .is_none()
        );

        let mut duplicated = (*ast.projection).clone();
        duplicated
            .program
            .stmts
            .push(duplicated.program.stmts[0].clone());
        let duplicated = ClassSourceMethodAst {
            projection: std::sync::Arc::new(duplicated),
        };
        let mut duplicate_budget = fresh_budget();
        assert!(
            class_source_invoke_ast_sites(
                &duplicated,
                &[uses[0].producer.clone()],
                &mut duplicate_budget
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn same_class_invoke_inventory_requires_complete_exact_sites() {
        let (ast, keys) = two_site_ast();
        let mut budget = fresh_budget();
        assert_eq!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &keys,
                &mut budget
            )
            .unwrap(),
            Some(())
        );

        let mut omitted_one = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &keys[..1],
                &mut omitted_one
            )
            .unwrap()
            .is_none()
        );
        let mut omitted_all = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &[],
                &mut omitted_all
            )
            .unwrap()
            .is_none()
        );

        let mut wrong_target = keys.clone();
        wrong_target[0].target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Virtual,
            "sample/Box",
            "different",
            keys[0].target.descriptor(),
            false,
        );
        let mut wrong_target_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &wrong_target,
                &mut wrong_target_budget
            )
            .unwrap()
            .is_none()
        );

        let mut wrong_opcode = keys.clone();
        wrong_opcode[0].opcode = 0xb8;
        let mut wrong_opcode_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &wrong_opcode,
                &mut wrong_opcode_budget
            )
            .unwrap()
            .is_none()
        );

        let mut foreign_owner = keys.clone();
        foreign_owner[0].target = crate::facts::CallTarget::new(
            crate::facts::InvokeKind::Virtual,
            "sample/Other",
            "pick",
            keys[0].target.descriptor(),
            false,
        );
        let mut foreign_owner_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &foreign_owner,
                &mut foreign_owner_budget
            )
            .unwrap()
            .is_none()
        );

        let mut duplicate_expected = keys.clone();
        duplicate_expected.push(keys[0].clone());
        let mut duplicate_expected_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &duplicate_expected,
                &mut duplicate_expected_budget
            )
            .unwrap()
            .is_none()
        );

        let mut duplicate_actual_source = (*ast.projection).clone();
        let duplicate_entry = duplicate_actual_source.call_targets[0].clone();
        duplicate_actual_source.call_targets.push(duplicate_entry);
        let duplicate_actual = ClassSourceMethodAst {
            projection: std::sync::Arc::new(duplicate_actual_source),
        };
        let mut duplicate_actual_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &duplicate_actual,
                b"sample/Box",
                &keys,
                &mut duplicate_actual_budget
            )
            .unwrap()
            .is_none()
        );

        let mut unknown_opcode_source = (*ast.projection).clone();
        unknown_opcode_source.call_targets[0].1 = 0xff;
        let unknown_opcode = ClassSourceMethodAst {
            projection: std::sync::Arc::new(unknown_opcode_source),
        };
        let mut unknown_opcode_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &unknown_opcode,
                b"sample/Box",
                &keys,
                &mut unknown_opcode_budget
            )
            .unwrap()
            .is_none()
        );

        let mut incomplete_source = (*ast.projection).clone();
        incomplete_source.complete_code = false;
        let incomplete = ClassSourceMethodAst {
            projection: std::sync::Arc::new(incomplete_source),
        };
        let mut incomplete_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &incomplete,
                b"sample/Box",
                &keys,
                &mut incomplete_budget
            )
            .unwrap()
            .is_none()
        );

        let mut duplicate_bci_source = (*ast.projection).clone();
        duplicate_bci_source.instruction_bcis.push(3);
        duplicate_bci_source.instruction_count += 1;
        let duplicate_bci = ClassSourceMethodAst {
            projection: std::sync::Arc::new(duplicate_bci_source),
        };
        let mut duplicate_bci_budget = fresh_budget();
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &duplicate_bci,
                b"sample/Box",
                &keys,
                &mut duplicate_bci_budget
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn same_class_invoke_inventory_accepts_complete_empty_inventory() {
        let (ast, _) = ast();
        let mut source = (*ast.projection).clone();
        source.program.stmts.clear();
        source.call_targets.clear();
        source.instruction_bcis = vec![1];
        source.instruction_count = 1;
        let no_calls = ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        };
        let mut budget = fresh_budget();
        assert_eq!(
            class_source_same_class_invoke_inventory_matches(
                &no_calls,
                b"sample/Box",
                &[],
                &mut budget
            )
            .unwrap(),
            Some(())
        );
    }

    #[test]
    fn same_class_invoke_inventory_matches_raw_owner_name_and_descriptor() {
        use jarde_reader::model::JvmBytes;
        let (ast, mut keys) = two_site_ast();
        let owner = JvmBytes::from_unicode("sample/𐐀Owner");
        let name = JvmBytes::from_unicode("𐐀Call");
        let descriptor = JvmBytes::from_unicode("(Lsample/𐐀Type;)Lsample/𐐀Type;");
        for key in &mut keys {
            key.target = crate::facts::CallTarget::from_raw(
                key.target.kind(),
                owner.clone(),
                name.clone(),
                descriptor.clone(),
                false,
            );
        }
        let mut source = (*ast.projection).clone();
        source.call_targets = keys
            .iter()
            .map(|key| (key.call_bci, key.opcode, key.target.clone()))
            .collect();
        let ast = ClassSourceMethodAst {
            projection: std::sync::Arc::new(source),
        };
        assert_eq!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                &owner.0,
                &keys,
                &mut fresh_budget()
            )
            .unwrap(),
            Some(())
        );
        assert!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                "sample/𐐀Owner".as_bytes(),
                &keys,
                &mut fresh_budget()
            )
            .unwrap()
            .is_none()
        );
        for (bad_name, bad_descriptor) in [
            (JvmBytes("𐐀Call".as_bytes().to_vec()), descriptor.clone()),
            (
                name.clone(),
                JvmBytes("(Lsample/𐐀Type;)Lsample/𐐀Type;".as_bytes().to_vec()),
            ),
            (JvmBytes(vec![0xed, 0xa0, 0x80]), descriptor.clone()),
        ] {
            let mut wrong = keys.clone();
            wrong[0].target = crate::facts::CallTarget::from_raw(
                wrong[0].target.kind(),
                owner.clone(),
                bad_name,
                bad_descriptor,
                false,
            );
            assert!(
                class_source_same_class_invoke_inventory_matches(
                    &ast,
                    &owner.0,
                    &wrong,
                    &mut fresh_budget()
                )
                .unwrap()
                .is_none()
            );
        }
    }

    #[test]
    fn same_class_invoke_inventory_propagates_budget_and_cancellation() {
        let (ast, keys) = two_site_ast();
        let mut exhausted = Budget::new(Limits {
            ir_items: 0,
            analysis_steps: 0,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &keys,
                &mut exhausted
            ),
            Err(crate::stop::StopReason::Budget { .. })
        ));

        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(Limits::default(), token);
        assert!(matches!(
            class_source_same_class_invoke_inventory_matches(
                &ast,
                b"sample/Box",
                &keys,
                &mut cancelled
            ),
            Err(crate::stop::StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn invoke_site_resolver_refuses_zero_ast_match_and_foreign_caller() {
        let (ast, key) = ast();
        let mut no_call_source = (*ast.projection).clone();
        no_call_source.program.stmts.clear();
        let no_call_ast = ClassSourceMethodAst {
            projection: std::sync::Arc::new(no_call_source),
        };
        let mut no_call_budget = fresh_budget();
        assert!(
            class_source_invoke_ast_sites(
                &no_call_ast,
                std::slice::from_ref(&key),
                &mut no_call_budget
            )
            .unwrap()
            .is_none()
        );

        let mut foreign_source = (*ast.projection).clone();
        let foreign_method = PhysicalMethodId {
            name: JvmBytes(b"foreign".to_vec()),
            ..foreign_source.member.clone()
        };
        let StmtKind::Return { value: Some(call) } = &mut foreign_source.program.stmts[0].kind
        else {
            panic!("fixture call is the return value")
        };
        call.origin =
            OriginSet::new(crate::source_map::Origin::direct(3).in_method(&foreign_method));
        let foreign_ast = ClassSourceMethodAst {
            projection: std::sync::Arc::new(foreign_source),
        };
        let mut foreign_budget = fresh_budget();
        assert!(
            class_source_invoke_ast_sites(&foreign_ast, &[key], &mut foreign_budget)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn required_site_scan_propagates_budget_stop_and_cancellation() {
        let (ast, key) = ast();
        let mut exhausted = Budget::new(Limits {
            ir_items: 0,
            analysis_steps: 0,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            class_source_invoke_ast_sites(&ast, std::slice::from_ref(&key), &mut exhausted),
            Err(crate::stop::StopReason::Budget { .. })
        ));

        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(Limits::default(), token);
        assert!(matches!(
            class_source_invoke_ast_sites(&ast, &[key], &mut cancelled),
            Err(crate::stop::StopReason::Cancelled { .. })
        ));
    }
}

/// The report of a run that stopped: no text, no segments, and an execution plane that says so.
fn stopped(
    method: String,
    profile: SourceTarget,
    runtime_profile: jarde_reader::view::RuntimeProfile,
    selection: &RecoveryEvidenceRequest,
    reason: StopReason,
    budget: &Budget,
) -> RecoveryReport {
    let execution = stop_execution(&reason, budget.usage());
    let diagnostic = stop_diagnostic(&reason);
    stopped_report(
        method,
        profile,
        runtime_profile,
        selection,
        reason,
        execution,
        vec![diagnostic],
    )
}

/// Construct the uncommitted result of an upstream proof that stopped before recovery began.
///
/// The caller retains the original Error or published report and supplies its execution and
/// all diagnostics without polling again. Non-counted bounds retain their actual execution
/// dimension even though recovery describes them with the existing interruption vocabulary.
pub fn stopped_before_recovery(
    request: &RecoveryRequest<'_>,
    reason: StopReason,
    execution: ExecutionReport,
    diagnostics: Vec<Diagnostic>,
) -> RecoveryReport {
    assert!(
        !matches!(execution, ExecutionReport::Complete { .. }),
        "an upstream proof stop cannot have complete execution"
    );
    stopped_report(
        format!(
            "{}{}",
            request.facts.method().name(),
            request.facts.method().descriptor()
        ),
        request.source_target,
        request.runtime_profile.clone(),
        &request.evidence,
        reason,
        execution,
        diagnostics,
    )
}

fn stopped_report(
    method: String,
    profile: SourceTarget,
    runtime_profile: jarde_reader::view::RuntimeProfile,
    selection: &RecoveryEvidenceRequest,
    reason: StopReason,
    execution: ExecutionReport,
    diagnostics: Vec<Diagnostic>,
) -> RecoveryReport {
    RecoveryReport {
        input_origin: RecoveryInputOrigin::CallerSupplied,
        method,
        source_target: profile,
        runtime_profile,
        rules: Vec::new(),
        representation: Representation::Bytecode,
        quality: Quality::Fallback,
        syntax_status: SyntaxStatus::NotJava,
        compile_status: CompileStatus::NotAttempted,
        semantic_validation: SemanticValidation::Unproven,
        verification: VerificationStatus::NotPerformed,
        execution,
        outcome: RecoveryOutcome::Stopped(reason.clone()),
        // Nothing was committed, so there is no content to describe. A stop is never classified from
        // whatever the failed run had built or written before it refused.
        content: RecoveryContent::NotProduced,
        text: String::new(),
        source_map: SourceMap::default(),
        projection_proof: None,
        regions: Vec::new(),
        lambdas: Vec::new(),
        concats: Vec::new(),
        accessors: Vec::new(),
        bridges: Vec::new(),
        news: Vec::new(),
        fields: Vec::new(),
        enum_switches: Vec::new(),
        init: None,
        declaration: None,
        fallbacks: Vec::new(),
        // Nothing of a selected category was materialized, and the status list says exactly that
        // rather than leaving an empty `Vec` to be read as "this body has no such evidence".
        evidence: RecoveryEvidence::pending(selection),
        // No artifact was committed, so this run publishes no binding and compares nothing: the
        // verdict states that the artifact the request named could not be checked against one.
        artifact: RecoveryArtifact::not_produced(selection.expected_artifact()),
        aliased_names: Vec::new(),
        proof_obligations: Vec::new(),
        parameter_names: Vec::new(),
        diagnostics,
    }
}

/// The report of a run whose own evidence selection cannot be answered for this body.
///
/// The refusal is the *request's* fact, not the body's: the decode succeeded, the run could have
/// presented the method, and what it cannot do is apply the selection the caller stated. So nothing
/// is presented — a refused selection is never widened into a full-evidence delivery, and a category
/// this entry does not materialize is never answered with nothing — every category the request
/// selected states `NotPerformed`, and the report carries the refusal's own code and position.
fn refused(
    method: String,
    profile: SourceTarget,
    runtime_profile: jarde_reader::view::RuntimeProfile,
    selection: &RecoveryEvidenceRequest,
    refusal: EvidenceRefusal,
    budget: &Budget,
) -> RecoveryReport {
    let reason = StopReason::EvidenceRefused {
        code: refusal.code,
        at: refusal.at,
        message: refusal.message,
    };
    RecoveryReport {
        input_origin: RecoveryInputOrigin::CallerSupplied,
        method,
        source_target: profile,
        runtime_profile,
        rules: Vec::new(),
        representation: Representation::Bytecode,
        quality: Quality::Fallback,
        syntax_status: SyntaxStatus::NotJava,
        compile_status: CompileStatus::NotAttempted,
        semantic_validation: SemanticValidation::Unproven,
        verification: VerificationStatus::NotPerformed,
        execution: stop_execution(&reason, budget.usage()),
        outcome: RecoveryOutcome::Stopped(reason.clone()),
        content: RecoveryContent::NotProduced,
        text: String::new(),
        source_map: SourceMap::default(),
        projection_proof: None,
        regions: Vec::new(),
        lambdas: Vec::new(),
        concats: Vec::new(),
        accessors: Vec::new(),
        bridges: Vec::new(),
        news: Vec::new(),
        fields: Vec::new(),
        enum_switches: Vec::new(),
        init: None,
        declaration: None,
        fallbacks: Vec::new(),
        evidence: RecoveryEvidence::pending(selection),
        // No artifact was committed — the selection itself was refused before one — so this run
        // publishes no binding and compares nothing.
        artifact: RecoveryArtifact::not_produced(selection.expected_artifact()),
        aliased_names: Vec::new(),
        proof_obligations: Vec::new(),
        parameter_names: Vec::new(),
        diagnostics: vec![stop_diagnostic(&reason)],
    }
}

/// The execution plane one stop states, in the fact layer's own vocabulary.
fn stop_execution(reason: &StopReason, usage: UsageSnapshot) -> ExecutionReport {
    match reason {
        StopReason::IrTableMissing { .. } => ExecutionReport::Partial {
            reason: TerminationReason::Unsupported {
                code: "jre_ir_table_missing".to_string(),
            },
            usage,
        },
        StopReason::EvidenceRefused { code, .. } => ExecutionReport::Partial {
            reason: TerminationReason::Unsupported {
                code: (*code).to_string(),
            },
            usage,
        },
        StopReason::Budget { dimension, .. } => ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: *dimension,
            },
            usage,
        },
        StopReason::Cancelled { .. } => ExecutionReport::Cancelled { usage },
        StopReason::Interrupted { code, .. } => ExecutionReport::Partial {
            reason: TerminationReason::Error {
                code: (*code).to_string(),
            },
            usage,
        },
    }
}

/// The one diagnostic a stop states: its code, its severity and its sentence, in the vocabulary the
/// fact layer already uses.
fn stop_diagnostic(reason: &StopReason) -> Diagnostic {
    let (code, severity) = match reason {
        StopReason::IrTableMissing { .. } => ("jre_ir_table_missing", DiagnosticSeverity::Error),
        StopReason::EvidenceRefused { code, .. } => (*code, DiagnosticSeverity::Error),
        StopReason::Budget {
            dimension: BudgetDimension::ElapsedMillis,
            ..
        } => (
            crate::stop::BUDGET_INTERRUPTED_CODE,
            DiagnosticSeverity::Error,
        ),
        StopReason::Budget { .. } => ("jre_output_budget", DiagnosticSeverity::Error),
        StopReason::Cancelled { .. } => ("jre_cancelled", DiagnosticSeverity::Warning),
        StopReason::Interrupted { code, .. } => (*code, DiagnosticSeverity::Error),
    };
    let message = match reason {
        StopReason::IrTableMissing { table } => format!(
            "the payload of this run has no {table} table, so no body can be presented from it"
        ),
        StopReason::Budget {
            dimension,
            written,
            limit,
            at,
            ..
        } => format!(
            "the run stopped on {dimension:?} after {written} byte(s) of {limit}, at {}",
            at.map_or("no node".to_string(), |bci| format!("BCI {bci}"))
        ),
        StopReason::Cancelled { at } => format!(
            "the run was cancelled{}",
            at.map_or(String::new(), |bci| format!(" at BCI {bci}"))
        ),
        StopReason::Interrupted { code, at } => match *code {
            // The three ways this run can be interrupted at a node are different facts about it —
            // "the input went deeper than the bound", "the walk was back inside a structure it is
            // already building" and "a budget poll refused" — and the message names which one
            // stopped it, at which node. The budget's own wording is the one it always had.
            crate::stop::RECURSION_REENTRY_CODE => format!(
                "the recovery recursion re-entered a block this run had already entered and cannot \
                 complete it: the run stopped at the recursion bound ({code}) at {}",
                at.map_or("no node".to_string(), |bci| format!("BCI {bci}"))
            ),
            crate::stop::RECURSION_BOUND_CODE => format!(
                "the recovery recursion reached its explicit depth bound ({code}) at {}",
                at.map_or("no node".to_string(), |bci| format!("BCI {bci}"))
            ),
            crate::stop::BUDGET_INTERRUPTED_CODE => format!(
                "the budget interrupted the run ({code}) at {}",
                at.map_or("no node".to_string(), |bci| format!("BCI {bci}"))
            ),
            crate::stop::SOURCE_MAP_MISMATCH_CODE => format!(
                "the source-map replay of this run did not agree with the artifact the committing                  pass wrote: the map cannot be attached to that text, so it is not delivered and the                  artifact is left exactly as it was ({code})"
            ),
            _ => format!(
                "the run was interrupted ({code}) at {}",
                at.map_or("no node".to_string(), |bci| format!("BCI {bci}"))
            ),
        },
        StopReason::EvidenceRefused { message, .. } => message.clone(),
    };
    diagnostic(code, severity, &message)
}

/// One diagnostic in the fact layer's vocabulary.
fn diagnostic(code: &str, severity: DiagnosticSeverity, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_string(),
        severity,
        message: message.to_string(),
        provenance: None,
    }
}

#[cfg(test)]
mod class_initializer_candidate_tests {
    use super::*;
    use jarde_reader::budget::{Budget, Limits};

    #[test]
    fn candidate_expression_charging_stops_at_the_shared_value_depth_bound() {
        let mut expression = crate::ast::Expr::direct(crate::ast::ExprKind::Integer(1), 7);
        for _ in 0..=build::MAX_VALUE_DEPTH {
            expression = crate::ast::Expr::direct(
                crate::ast::ExprKind::Not {
                    value: Box::new(expression),
                },
                7,
            );
        }
        let mut budget = Budget::new(Limits {
            ir_items: 1_000,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });

        let stopped = charge_expression_tree(&expression, &mut budget)
            .expect_err("future AST shapes must not make this traversal unbounded");
        assert_eq!(
            stopped,
            StopReason::Interrupted {
                code: crate::stop::RECURSION_BOUND_CODE,
                at: Some(7),
            }
        );
    }

    #[test]
    fn candidate_expression_charging_includes_a_member_creation_qualifier() {
        let mut qualifier = crate::ast::Expr::direct(crate::ast::ExprKind::Integer(1), 7);
        for _ in 0..=build::MAX_VALUE_DEPTH {
            qualifier = crate::ast::Expr::direct(
                crate::ast::ExprKind::Not {
                    value: Box::new(qualifier),
                },
                7,
            );
        }
        let expression = crate::ast::Expr::direct(
            crate::ast::ExprKind::New {
                ty: "sample.SimpleOuter$Inner".to_string(),
                qualifier: Some(Box::new(qualifier)),
                member_name: Some("Inner".to_string()),
                diamond: false,
                args: Vec::new(),
            },
            8,
        );
        let mut budget = Budget::new(Limits {
            ir_items: 1_000,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });

        let stopped = charge_expression_tree(&expression, &mut budget)
            .expect_err("a qualified receiver is part of the candidate's bounded AST");
        assert_eq!(
            stopped,
            StopReason::Interrupted {
                code: crate::stop::RECURSION_BOUND_CODE,
                at: Some(7),
            }
        );
    }
}

#[cfg(test)]
mod lambda_helper_instruction_coverage_tests {
    use super::*;
    use crate::ast::{Expr, ExprKind, Stmt, StmtKind};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };
    use std::collections::BTreeMap;

    fn helper(instruction_bcis: Vec<u32>) -> ClassSourceMethodAstSource {
        let member = jarde_reader::model::PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("lambda-coverage-test".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("lambda-coverage-test".to_owned()),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"lambda$test$0".to_vec()),
            descriptor: JvmBytes(b"()I".to_vec()),
        };
        let origin = OriginSet::new(crate::source_map::Origin::direct(0));
        let program = build::Program {
            stmts: vec![Stmt::new(
                StmtKind::Return {
                    value: Some(Expr::new(ExprKind::Integer(1), origin.clone())),
                },
                origin,
            )],
            field_increments: BTreeMap::new(),
            statements: 1,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };
        ClassSourceMethodAstSource {
            program,
            declared_types: None,
            declared_types_cause: None,
            member,
            declaring_class: None,
            parameter_names: Vec::new(),
            parameter_slots: Vec::new(),
            complete_code: true,
            has_exception_handlers: false,
            instruction_count: instruction_bcis.len(),
            instruction_bcis,
            instruction_opcodes: Vec::new(),
            call_targets: Vec::new(),
            anonymous_constructor_initializer_bci: None,
            generic_call_init: None,
            instance_field_write_evidence: None,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        }
    }

    #[test]
    fn equal_node_and_instruction_counts_do_not_cover_an_extra_physical_instruction() {
        let mismatched = helper(vec![0, 1]);
        assert_eq!(program_node_count(&mismatched.program), 2);
        assert_eq!(mismatched.instruction_count, 2);
        assert!(
            !lambda_helper_instruction_coverage(&mismatched),
            "an extra physical effect/instruction with coincident counts must refuse the helper"
        );

        let exact = helper(vec![0]);
        assert!(lambda_helper_instruction_coverage(&exact));
    }
}

/// The lambda-inline plan over constructed same-run helper and caller ASTs: the multi-statement
/// block the oracle donor recovers to, and the captures, adaptations and reads it refuses.
#[cfg(test)]
mod lambda_inline_plan_tests {
    use super::*;
    use crate::ast::{
        AssignOp, BinaryOp, Expr, ExprKind, LambdaBody, LambdaParam, Stmt, StmtKind, Type,
    };
    use crate::source_map::{Origin, OriginSet};
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ByteSpan, ClassBytesId, Digest, JvmBytes, JvmString, PhysicalClassLocation,
        PhysicalDefinitionId, PhysicalVariant, SnapshotId,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    fn member(name: &str, descriptor: &str) -> PhysicalMethodId {
        PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("lambda-inline-test".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("lambda-inline-test".to_owned()),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
        }
    }

    fn local(name: &str) -> Expr {
        Expr::direct(ExprKind::Local(name.to_owned()), 0)
    }

    fn int(value: i64) -> Expr {
        Expr::direct(ExprKind::Integer(value), 0)
    }

    fn call(receiver: Option<&str>, name: &str, args: Vec<Expr>) -> Expr {
        Expr::direct(
            ExprKind::Call {
                receiver: receiver
                    .map(|owner| Box::new(Expr::direct(ExprKind::Path(owner.to_owned()), 0))),
                name: name.to_owned(),
                args,
            },
            0,
        )
    }

    fn program(stmts: Vec<Stmt>) -> build::Program {
        let statements = stmts.len();
        build::Program {
            stmts,
            field_increments: BTreeMap::new(),
            statements,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        }
    }

    fn source(
        program: build::Program,
        member: PhysicalMethodId,
        parameter_names: Vec<&str>,
    ) -> ClassSourceMethodAstSource {
        ClassSourceMethodAstSource {
            program,
            declared_types: None,
            declared_types_cause: None,
            member,
            declaring_class: None,
            parameter_names: parameter_names
                .into_iter()
                .map(|name| Some(name.to_owned()))
                .collect(),
            parameter_slots: Vec::new(),
            complete_code: true,
            has_exception_handlers: false,
            instruction_count: 0,
            instruction_bcis: Vec::new(),
            instruction_opcodes: Vec::new(),
            call_targets: Vec::new(),
            anonymous_constructor_initializer_bci: None,
            generic_call_init: None,
            instance_field_write_evidence: None,
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::MethodAstSource),
        }
    }

    /// States every node's anchor as its own BCI, in a stable order, and returns those BCIs: the
    /// physical instruction set a complete helper body anchors to.
    fn number(stmts: &mut [Stmt]) -> Vec<u32> {
        fn statement(stmt: &mut Stmt, next: &mut u32, bcis: &mut Vec<u32>) {
            let bci = *next;
            *next += 1;
            stmt.origin = OriginSet::new(Origin::direct(bci));
            bcis.push(bci);
            let _ = stmt.declared_field;
            if let StmtKind::If {
                then_body,
                else_body,
                ..
            } = &mut stmt.kind
            {
                for inner in then_body.iter_mut().chain(else_body.iter_mut()) {
                    statement(inner, next, bcis);
                }
            }
        }
        let mut next = 0;
        let mut bcis = Vec::new();
        for stmt in stmts.iter_mut() {
            statement(stmt, &mut next, &mut bcis);
        }
        for_each_statement_expression_mut(stmts, &mut |expression| {
            let bci = next;
            next += 1;
            expression.origin = OriginSet::new(Origin::direct(bci));
            bcis.push(bci);
        });
        bcis
    }

    /// The oracle donor's recovered shape: an ordered call, a field update, and the `if` whose
    /// `then` throws and whose `else` holds the local, the trailing call and the `return`.
    fn donor_statements() -> Vec<Stmt> {
        let stmt = |kind: StmtKind| Stmt::new(kind, OriginSet::new(Origin::direct(0)));
        vec![
            stmt(StmtKind::Expr(call(
                Some("events"),
                "add",
                vec![local("captured"), local("value")],
            ))),
            stmt(StmtKind::FieldAssign {
                receiver: None,
                name: "bodyCalls".to_owned(),
                op: AssignOp::Add,
                value: int(1),
            }),
            stmt(StmtKind::If {
                cond: Expr::direct(
                    ExprKind::Binary {
                        op: BinaryOp::Less,
                        left: Box::new(local("value")),
                        right: Box::new(int(0)),
                    },
                    0,
                ),
                then_body: vec![stmt(StmtKind::Throw {
                    value: call(
                        None,
                        "illegalState",
                        vec![Expr::direct(
                            ExprKind::Str(jarde_reader::model::JvmString::from_unicode("negative")),
                            0,
                        )],
                    ),
                })],
                else_body: vec![
                    stmt(StmtKind::Declare {
                        ty: Type::Int,
                        source_type_name: None,
                        name: "doubled".to_owned(),
                        value: Some(Expr::direct(
                            ExprKind::Binary {
                                op: BinaryOp::Multiply,
                                left: Box::new(local("value")),
                                right: Box::new(int(2)),
                            },
                            0,
                        )),
                    }),
                    stmt(StmtKind::Expr(call(
                        Some("events"),
                        "add",
                        vec![local("doubled")],
                    ))),
                    stmt(StmtKind::Return {
                        value: Some(Expr::direct(
                            ExprKind::Binary {
                                op: BinaryOp::Add,
                                left: Box::new(local("captured")),
                                right: Box::new(local("doubled")),
                            },
                            0,
                        )),
                    }),
                ],
            }),
        ]
    }

    struct Fixture {
        candidate: ClassSourceLambdaHelperCandidate,
        helper_ast: ClassSourceMethodAst,
    }

    /// A static companion (`implementation_kind` 6) whose site is `LambdaDonor.lambda$build$0(
    /// captured, value)` at BCI 1 / CP 7; `capture` writes the first argument.
    fn fixture(donor: Vec<Stmt>, capture: Expr) -> Fixture {
        fixture_with(donor, capture, local("arg1"))
    }

    fn fixture_with(donor: Vec<Stmt>, capture: Expr, trailing: Expr) -> Fixture {
        fixture_with_site(donor, capture, trailing, Some("(I)I"), Some("(I)I"))
    }

    /// `sam`/`instantiated` are the method types the same run's site evidence states (`None`:
    /// the bootstrap stated none).
    fn fixture_with_site(
        donor: Vec<Stmt>,
        capture: Expr,
        trailing: Expr,
        sam: Option<&str>,
        instantiated: Option<&str>,
    ) -> Fixture {
        let helper = member("lambda$build$0", "(II)I");
        let mut donor = donor;
        let bcis = number(&mut donor);
        let mut helper_source = source(program(donor), helper.clone(), vec!["captured", "value"]);
        helper_source.instruction_bcis = bcis;
        helper_source.instruction_count = helper_source.instruction_bcis.len();
        let helper_ast = ClassSourceMethodAst {
            projection: Arc::new(helper_source),
        };
        let lambda = Expr::new(
            ExprKind::Lambda {
                params: vec![LambdaParam {
                    ty: Type::Int,
                    name: "arg1".to_owned(),
                }],
                body: LambdaBody::Expression(Box::new(call(
                    Some("probe.LambdaDonor"),
                    "lambda$build$0",
                    vec![capture, trailing],
                ))),
            },
            OriginSet::new(Origin::direct(1).with_cp(7)),
        );
        let mut caller_stmts = vec![Stmt::new(
            StmtKind::Return {
                value: Some(lambda),
            },
            OriginSet::new(Origin::direct(0)),
        )];
        number(&mut caller_stmts);
        let caller_member = member("build", "(I)Lprobe/IntAction;");
        // The site's own anchor, which the plan locates the lambda by. Every other caller node
        // names no member, the way the lowering's own nodes do.
        for_each_statement_expression_mut(&mut caller_stmts, &mut |expression| {
            if matches!(expression.kind, ExprKind::Lambda { .. }) {
                expression.origin = OriginSet::new(Origin::direct(1).with_cp(7));
            }
        });
        let mut caller_program = program(caller_stmts);
        // The same run's site evidence for exactly this indy: SAM and instantiated method types.
        let method_type = |text: Option<&str>| text.map(|text| JvmBytes(text.as_bytes().to_vec()));
        caller_program
            .lambdas
            .push(crate::method_build::LambdaSite {
                use_site: 1,
                site_cp: 7,
                bootstrap_index: 0,
                sam_name: JvmBytes(b"apply".to_vec()),
                sam_descriptor: JvmBytes(b"(I)I".to_vec()),
                evidence: crate::lambda::Evidence {
                    bootstrap: Some("java/lang/invoke/LambdaMetafactory.metafactory".to_owned()),
                    bootstrap_arguments: 3,
                    sam_method_type: method_type(sam),
                    instantiated_method_type: method_type(instantiated),
                    implementation: None,
                },
                form: Some(crate::lambda::LambdaForm::Lambda),
                typed_reference: false,
                refusal: None,
                captures: Vec::new(),
                unclosed_body_bcis: None,
            });
        let projection = LambdaHelperProjectionSource {
            program: caller_program,
            facts: crate::facts::RecoveryFacts::new(crate::facts::MethodFacts::new(
                "build",
                "(I)Lprobe/IntAction;",
                1,
            )),
            declaration: None,
            declared_types_cause: None,
            member: caller_member.clone(),
        };
        let candidate = ClassSourceLambdaHelperCandidate {
            member: caller_member,
            helper,
            helper_owner: JvmBytes(b"probe/LambdaDonor".to_vec()),
            bootstrap_index: 0,
            implementation_index: 0,
            use_site: 1,
            site_cp: 7,
            implementation_kind: 6,
            projection: Arc::new(projection),
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::candidate(),
        };
        Fixture {
            candidate,
            helper_ast,
        }
    }

    fn budget(ir_items: u64) -> Budget {
        limited(ir_items, 1000)
    }

    fn limited(ir_items: u64, analysis_steps: u64) -> Budget {
        Budget::new(Limits {
            ir_items,
            analysis_steps,
            output_bytes: 1000,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    fn plan(
        fixture: &Fixture,
        caller_parameters: &[&str],
        budget: &mut Budget,
    ) -> Result<Option<ClassSourceLambdaInline>, StopReason> {
        let names: Vec<Option<String>> = caller_parameters
            .iter()
            .map(|name| Some((*name).to_owned()))
            .collect();
        plan_class_source_lambda_inline(&fixture.candidate, &fixture.helper_ast, &names, budget)
    }

    #[test]
    fn multi_statement_donor_plans_a_bound_block_in_source_order() {
        let fixture = fixture(donor_statements(), local("captured"));
        let plan = plan(&fixture, &["captured"], &mut budget(10_000))
            .unwrap()
            .expect("a plan");
        assert_eq!(plan.params.len(), 1);
        assert_eq!(plan.params[0].name, "value");
        let LambdaBody::Block(stmts) = &plan.body else {
            panic!("a multi-statement donor plans a block, got {:?}", plan.body);
        };
        assert_eq!(stmts.len(), 3);
        // The ordered call keeps both reads: the capture verbatim, the SAM parameter by name.
        let StmtKind::Expr(Expr {
            kind: ExprKind::Call { args, .. },
            ..
        }) = &stmts[0].kind
        else {
            panic!("{:?}", stmts[0].kind);
        };
        assert!(matches!(&args[0].kind, ExprKind::Local(name) if name == "captured"));
        assert!(matches!(&args[1].kind, ExprKind::Local(name) if name == "value"));
        assert!(
            matches!(&stmts[1].kind, StmtKind::FieldAssign { name, .. } if name == "bodyCalls")
        );
        let StmtKind::If {
            then_body,
            else_body,
            ..
        } = &stmts[2].kind
        else {
            panic!("{:?}", stmts[2].kind);
        };
        assert!(matches!(
            then_body.as_slice(),
            [Stmt {
                kind: StmtKind::Throw { .. },
                ..
            }]
        ));
        assert_eq!(else_body.len(), 3);
        assert!(matches!(&else_body[0].kind, StmtKind::Declare { name, .. } if name == "doubled"));
        let StmtKind::Return { value: Some(value) } = &else_body[2].kind else {
            panic!("{:?}", else_body[2].kind);
        };
        // The helper's own local read is bound to the declaration that moved with it.
        let ExprKind::Binary { left, right, .. } = &value.kind else {
            panic!("{:?}", value.kind);
        };
        assert!(matches!(&left.kind, ExprKind::Local(name) if name == "captured"));
        assert!(matches!(&right.kind, ExprKind::Local(name) if name == "doubled"));
        // The fixture's binding material carries no member (the way a retained lower states it):
        // the plan states the caller on the embedded capture and SAM reads, and the helper on every
        // donor node — including a donor node whose BCI equals an embedded caller node's BCI.
        let helper = &fixture.candidate.helper;
        let caller = &fixture.candidate.member;
        assert_eq!(stmts[2].origin.primary().method(), Some(helper));
        assert_eq!(value.origin.primary().method(), Some(helper));
        assert_eq!(args[0].origin.primary().method(), Some(caller));
        assert_eq!(args[1].origin.primary().method(), Some(caller));
        assert_eq!(stmts[0].origin.primary().method(), Some(helper));
        let capture_bci = args[0].origin.primary().bci();
        let mut same_bci_donor = false;
        let mut rebound_sam = 0;
        if for_each_statement_parts(stmts, &mut |part| {
            let origin = match part {
                StatementPart::Statement(statement) => &statement.origin,
                StatementPart::Expression(expression) => &expression.origin,
            };
            if origin.primary().bci() == capture_bci && origin.primary().method() == Some(helper) {
                same_bci_donor = true;
            }
            Ok(())
        })
        .is_err()
        {
            panic!("the parts walk charges nothing");
        }
        for_each_statement_expression(stmts, &mut |expression| {
            if let ExprKind::Local(name) = &expression.kind
                && name == "value"
                && expression.origin.primary().method() == Some(caller)
            {
                rebound_sam += 1;
            }
        });
        assert!(
            same_bci_donor,
            "donor and caller BCIs coincide in this fixture"
        );
        assert!(
            rebound_sam >= 2,
            "every SAM read is the caller's node: {rebound_sam}"
        );
    }

    #[test]
    fn same_bci_in_another_member_does_not_fill_a_coverage_hole() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        // One physical instruction of the helper is anchored only by a node that names another
        // member: the same number must not count as the helper's coverage.
        let other = member("other", "()V");
        let source = Arc::get_mut(&mut fixture.helper_ast.projection).unwrap();
        let bci = source.instruction_bcis[0];
        let foreign = Origin::direct(bci).in_method(&other);
        source.program.stmts[0].origin = OriginSet::derived_from(foreign.clone(), foreign);
        let hole = plan(&fixture, &["captured"], &mut budget(10_000)).unwrap();
        assert!(hole.is_none());
    }

    #[test]
    fn a_helper_or_caller_of_another_member_is_refused() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        Arc::get_mut(&mut fixture.candidate.projection)
            .unwrap()
            .member = member("elsewhere", "()V");
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn single_return_donor_keeps_its_expression_body() {
        let stmt = Stmt::new(
            StmtKind::Return {
                value: Some(Expr::direct(
                    ExprKind::Binary {
                        op: BinaryOp::Add,
                        left: Box::new(local("captured")),
                        right: Box::new(local("value")),
                    },
                    0,
                )),
            },
            OriginSet::new(Origin::direct(0)),
        );
        let fixture = fixture(vec![stmt], local("captured"));
        let plan = plan(&fixture, &["captured"], &mut budget(10_000))
            .unwrap()
            .expect("a plan");
        assert!(matches!(plan.body, LambdaBody::Expression(_)));
    }

    #[test]
    fn effectful_or_adapted_capture_is_refused() {
        let effectful = fixture(donor_statements(), call(None, "capture", Vec::new()));
        assert!(
            plan(&effectful, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
        let cast = fixture(
            donor_statements(),
            Expr::direct(
                ExprKind::Cast {
                    ty: Type::Int,
                    value: Box::new(local("captured")),
                    source_type_name: None,
                },
                0,
            ),
        );
        assert!(
            plan(&cast, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_sam_parameter_conversion_chain_is_refused_for_a_block() {
        let cast = Expr::direct(
            ExprKind::Cast {
                ty: Type::Int,
                value: Box::new(local("arg1")),
                source_type_name: None,
            },
            0,
        );
        let fixture = fixture_with(donor_statements(), local("captured"), cast.clone());
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
        // The same site on a single-return donor keeps the earlier expression behaviour.
        let single = vec![Stmt::new(
            StmtKind::Return {
                value: Some(Expr::direct(
                    ExprKind::Binary {
                        op: BinaryOp::Add,
                        left: Box::new(local("captured")),
                        right: Box::new(local("value")),
                    },
                    0,
                )),
            },
            OriginSet::new(Origin::direct(0)),
        )];
        let fixture = fixture_with(single, local("captured"), cast.clone());
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_sam_parameter_of_another_stated_type_is_refused() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        Arc::get_mut(&mut fixture.candidate.projection)
            .unwrap()
            .program
            .stmts
            .clear();
        let mut stmts = vec![Stmt::new(
            StmtKind::Return {
                value: Some(Expr::new(
                    ExprKind::Lambda {
                        params: vec![LambdaParam {
                            ty: Type::Long,
                            name: "value".to_owned(),
                        }],
                        body: LambdaBody::Expression(Box::new(call(
                            Some("LambdaDonor"),
                            "lambda$build$0",
                            vec![local("captured"), local("value")],
                        ))),
                    },
                    OriginSet::new(Origin::direct(1).with_cp(7)),
                )),
            },
            OriginSet::new(Origin::direct(0)),
        )];
        number(&mut stmts);
        let projection = Arc::get_mut(&mut fixture.candidate.projection).unwrap();
        projection.program = program(stmts);
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rewritten_parameter_unbound_read_and_nested_lambda_are_refused() {
        let mut donor = donor_statements();
        donor.insert(
            1,
            Stmt::new(
                StmtKind::Assign {
                    name: "value".to_owned(),
                    value: int(0),
                },
                OriginSet::new(Origin::direct(0)),
            ),
        );
        let rewritten = fixture(donor, local("captured"));
        assert!(
            plan(&rewritten, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );

        let mut donor = donor_statements();
        donor.insert(
            1,
            Stmt::new(
                StmtKind::Expr(local("unbound")),
                OriginSet::new(Origin::direct(0)),
            ),
        );
        let hole = fixture(donor, local("captured"));
        assert!(
            plan(&hole, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );

        let mut donor = donor_statements();
        donor.insert(
            1,
            Stmt::new(
                StmtKind::Expr(Expr::direct(
                    ExprKind::Lambda {
                        params: Vec::new(),
                        body: LambdaBody::Expression(Box::new(int(1))),
                    },
                    0,
                )),
                OriginSet::new(Origin::direct(0)),
            ),
        );
        let nested = fixture(donor, local("captured"));
        assert!(
            plan(&nested, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn throw_arm_may_not_read_the_else_block_local() {
        let mut donor = donor_statements();
        let StmtKind::If { then_body, .. } = &mut donor[2].kind else {
            unreachable!()
        };
        let StmtKind::Throw { value } = &mut then_body[0].kind else {
            unreachable!()
        };
        *value = local("doubled");
        let fixture = fixture(donor, local("captured"));
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn helper_local_shadowing_the_caller_scope_is_refused() {
        let fixture = fixture(donor_statements(), local("captured"));
        assert!(
            plan(&fixture, &["captured", "doubled"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_pattern_binds_its_name_only_in_its_guard_and_result() {
        use crate::ast::{TypeSwitchArm, TypeSwitchLabel};
        let expression = Expr::direct(
            ExprKind::TypeSwitch {
                selector: Box::new(local("selector")),
                arms: vec![
                    TypeSwitchArm {
                        label: TypeSwitchLabel::Type {
                            ty: "java.lang.String".to_owned(),
                            binding: "text".to_owned(),
                            guard: Some(Box::new(call(
                                None,
                                "test",
                                vec![local("text"), local("flag")],
                            ))),
                        },
                        value: local("text"),
                    },
                    TypeSwitchArm {
                        label: TypeSwitchLabel::Null,
                        value: local("text"),
                    },
                ],
                default: Some(Box::new(int(0))),
            },
            0,
        );
        let mut free = BTreeSet::new();
        collect_free_locals(&expression, &mut free);
        assert_eq!(
            free,
            BTreeSet::from(["selector", "text", "flag"].map(str::to_owned))
        );

        let bindings = free
            .iter()
            .map(|name| (name.clone(), local(name)))
            .collect();
        let mut reads = BTreeMap::new();
        count_parameter_reads(&expression, &bindings, &mut reads);
        assert_eq!(reads, free.into_iter().map(|name| (name, 1)).collect());
    }

    #[test]
    fn a_nested_record_pattern_binds_all_component_names_only_in_its_guard_and_result() {
        use crate::ast::{RecordComponentPattern, TypeSwitchArm, TypeSwitchLabel};
        let expression = Expr::direct(
            ExprKind::TypeSwitch {
                selector: Box::new(local("selector")),
                arms: vec![
                    TypeSwitchArm {
                        label: TypeSwitchLabel::Record {
                            ty: "Box".to_owned(),
                            components: vec![
                                RecordComponentPattern::Record {
                                    ty: "Pair".to_owned(),
                                    components: vec![
                                        RecordComponentPattern::Type {
                                            ty: "int".to_owned(),
                                            binding: "x".to_owned(),
                                        },
                                        RecordComponentPattern::Type {
                                            ty: "java.lang.String".to_owned(),
                                            binding: "s".to_owned(),
                                        },
                                    ],
                                },
                                RecordComponentPattern::Type {
                                    ty: "int".to_owned(),
                                    binding: "k".to_owned(),
                                },
                            ],
                            guard: Some(Box::new(call(
                                None,
                                "check",
                                vec![local("x"), local("outer_flag")],
                            ))),
                        },
                        value: call(None, "use", vec![local("s"), local("k")]),
                    },
                    TypeSwitchArm {
                        label: TypeSwitchLabel::Null,
                        value: local("s"),
                    },
                ],
                default: None,
            },
            0,
        );
        let mut free = BTreeSet::new();
        collect_free_locals(&expression, &mut free);
        assert_eq!(
            free,
            BTreeSet::from(["selector", "outer_flag", "s"].map(str::to_owned))
        );

        let bindings = free
            .iter()
            .map(|name| (name.clone(), local(name)))
            .collect();
        let mut reads = BTreeMap::new();
        count_parameter_reads(&expression, &bindings, &mut reads);
        assert_eq!(reads, free.into_iter().map(|name| (name, 1)).collect());
    }

    #[test]
    fn incomplete_instruction_coverage_is_refused() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        let source = Arc::get_mut(&mut fixture.helper_ast.projection).unwrap();
        source.instruction_bcis.pop();
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    /// A value-returning helper whose site drops the return to a void SAM is verifier-valid and
    /// the expression forwarding still inlines it (the lambda layer's `DropToVoid`); a block may
    /// not move its `return expr;` into a void arrow.
    #[test]
    fn value_helper_into_a_void_sam_is_refused_for_a_block_only() {
        let void_sam = fixture_with_site(
            donor_statements(),
            local("captured"),
            local("arg1"),
            Some("(I)V"),
            Some("(I)V"),
        );
        assert!(
            plan(&void_sam, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
        let single = vec![Stmt::new(
            StmtKind::Return {
                value: Some(Expr::direct(
                    ExprKind::Binary {
                        op: BinaryOp::Add,
                        left: Box::new(local("captured")),
                        right: Box::new(local("value")),
                    },
                    0,
                )),
            },
            OriginSet::new(Origin::direct(0)),
        )];
        let expression = fixture_with_site(
            single,
            local("captured"),
            local("arg1"),
            Some("(I)V"),
            Some("(I)V"),
        );
        assert!(
            plan(&expression, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn absent_or_adapted_site_return_evidence_refuses_a_block() {
        let absent = fixture_with_site(
            donor_statements(),
            local("captured"),
            local("arg1"),
            None,
            Some("(I)I"),
        );
        assert!(
            plan(&absent, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
        let adapted = fixture_with_site(
            donor_statements(),
            local("captured"),
            local("arg1"),
            Some("(I)I"),
            Some("(I)J"),
        );
        assert!(
            plan(&adapted, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
        // A site of another bootstrap row is not this site's evidence.
        let mut other_row = fixture(donor_statements(), local("captured"));
        let projection = Arc::get_mut(&mut other_row.candidate.projection).unwrap();
        projection.program.lambdas[0].bootstrap_index = 1;
        assert!(
            plan(&other_row, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn budget_stop_is_an_error_not_a_refusal() {
        let fixture = fixture(donor_statements(), local("captured"));
        assert!(matches!(
            plan(&fixture, &["captured"], &mut budget(0)),
            Err(StopReason::Budget { .. })
        ));
    }

    /// Rewrites the site's forwarding call onto a bare local receiver and states the candidate's
    /// implementation kind: the shape a captured-receiver companion's site takes.
    fn companion_on_local(fixture: &mut Fixture, receiver: &str, kind: u8) {
        let mut rewritten = false;
        let source = Arc::get_mut(&mut fixture.candidate.projection).unwrap();
        for_each_statement_expression_mut(&mut source.program.stmts, &mut |expression| {
            let ExprKind::Lambda {
                body: LambdaBody::Expression(body),
                ..
            } = &mut expression.kind
            else {
                return;
            };
            let ExprKind::Call {
                receiver: call_receiver,
                ..
            } = &mut body.kind
            else {
                return;
            };
            *call_receiver = Some(Box::new(local(receiver)));
            rewritten = true;
        });
        assert!(rewritten, "the fixture's site forwards through a call");
        fixture.candidate.implementation_kind = kind;
    }

    fn stmt(kind: StmtKind) -> Stmt {
        Stmt::new(kind, OriginSet::new(Origin::direct(0)))
    }

    /// A one-`return` companion that reads the receiver's own field: `this.prefix + value`.
    fn this_reading_donor() -> Vec<Stmt> {
        vec![stmt(StmtKind::Return {
            value: Some(Expr::direct(
                ExprKind::Binary {
                    op: BinaryOp::Add,
                    left: Box::new(Expr::direct(
                        ExprKind::Field {
                            receiver: Box::new(local("this")),
                            name: "prefix".to_owned(),
                        },
                        0,
                    )),
                    right: Box::new(local("value")),
                },
                0,
            )),
        })]
    }

    #[test]
    fn virtual_companion_on_exact_this_plans_like_the_special_one() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "this", 5);
        assert!(admits_on_this(&fixture, &mut budget(10_000)));
        let plan = plan(&fixture, &["captured"], &mut budget(10_000))
            .unwrap()
            .expect("a kind 5 companion forwarding on `this` is inlined");
        assert_eq!(plan.params.len(), 1);
        assert_eq!(plan.params[0].name, "value");
        let LambdaBody::Expression(body) = &plan.body else {
            panic!("{:?}", plan.body);
        };
        let ExprKind::Binary { left, right, .. } = &body.kind else {
            panic!("{:?}", body.kind);
        };
        // The donor's `this` reads the caller's own `this` the arrow captures, verbatim; the
        // companion's parameter reads the rebound SAM parameter.
        assert!(
            matches!(&left.kind, ExprKind::Field { receiver, name } if name == "prefix" && is_this_receiver(receiver))
        );
        assert!(matches!(&right.kind, ExprKind::Local(name) if name == "value"));
    }

    #[test]
    fn virtual_companion_on_another_receiver_owns_no_candidate_or_plan() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "other", 5);
        assert!(!admits_on_this(&fixture, &mut budget(10_000)));
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn special_companion_on_another_receiver_plans_nothing() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "other", 7);
        assert!(
            plan(&fixture, &["captured"], &mut budget(10_000))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn virtual_companion_without_a_site_arrow_owns_no_candidate() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "this", 5);
        let source = Arc::get_mut(&mut fixture.candidate.projection).unwrap();
        // The site's lambda is anchored nowhere the candidate states: no arrow, no receiver.
        source.program.lambdas.clear();
        source.program.stmts.clear();
        assert!(!admits_on_this(&fixture, &mut budget(10_000)));
    }

    #[test]
    fn forwarding_receiver_walk_is_charged_and_can_stop() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "this", 5);
        assert!(matches!(
            virtual_companions_forwarding_on_this(
                &fixture.candidate.projection.program,
                &[&lambda_helper(&fixture)],
                &mut limited(10_000, 0)
            ),
            Err(StopReason::Budget { .. })
        ));
    }

    #[test]
    fn forwarding_receiver_walk_charges_the_caller_once_however_many_kind5_sites() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "this", 5);
        let first = lambda_helper(&fixture);
        let mut second = first.clone();
        second.call_site = 3;
        second.site_cp = 9;
        // A second kind 5 site of the same caller, its arrow forwarding on `this` as well.
        let source = Arc::get_mut(&mut fixture.candidate.projection).unwrap();
        source.program.stmts.push(Stmt::new(
            StmtKind::Expr(Expr::new(
                ExprKind::Lambda {
                    params: Vec::new(),
                    body: LambdaBody::Expression(Box::new(Expr::direct(
                        ExprKind::Call {
                            receiver: Some(Box::new(local("this"))),
                            name: "lambda$build$0".to_owned(),
                            args: Vec::new(),
                        },
                        0,
                    ))),
                },
                OriginSet::new(Origin::direct(3).with_cp(9)),
            )),
            OriginSet::new(Origin::direct(2)),
        ));
        source.program.statements += 1;
        let program = source.program.clone();
        let mut one = budget(10_000);
        assert_eq!(
            virtual_companions_forwarding_on_this(&program, &[&first], &mut one).unwrap(),
            BTreeSet::from([(1, 7)])
        );
        let mut two = budget(10_000);
        assert_eq!(
            virtual_companions_forwarding_on_this(&program, &[&first, &second], &mut two).unwrap(),
            BTreeSet::from([(1, 7), (3, 9)])
        );
        // Both sites are answered by one walk of the same caller: the charge is the caller's,
        // not one walk per kind 5 site.
        assert!(one.usage().analysis_steps > 0);
        assert_eq!(one.usage().analysis_steps, two.usage().analysis_steps);
    }

    #[test]
    fn forwarding_receiver_walk_charges_nothing_without_a_kind5_helper() {
        let mut fixture = fixture(this_reading_donor(), local("captured"));
        companion_on_local(&mut fixture, "this", 6);
        let mut budget = budget(10_000);
        assert!(
            virtual_companions_forwarding_on_this(
                &fixture.candidate.projection.program,
                &[&lambda_helper(&fixture)],
                &mut budget
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(budget.usage().analysis_steps, 0);
    }

    /// Whether the receiver proof admits the fixture candidate's site.
    fn admits_on_this(fixture: &Fixture, budget: &mut Budget) -> bool {
        virtual_companions_forwarding_on_this(
            &fixture.candidate.projection.program,
            &[&lambda_helper(fixture)],
            budget,
        )
        .unwrap()
        .contains(&(fixture.candidate.use_site, fixture.candidate.site_cp))
    }

    /// The same-run helper reference the fixture's candidate was generated from.
    fn lambda_helper(fixture: &Fixture) -> crate::lambda::SyntheticLambdaHelperCandidate {
        crate::lambda::SyntheticLambdaHelperCandidate {
            call_site: fixture.candidate.use_site,
            site_cp: fixture.candidate.site_cp,
            bootstrap_index: fixture.candidate.bootstrap_index,
            implementation_index: fixture.candidate.implementation_index,
            implementation_kind: fixture.candidate.implementation_kind,
            capture_count: 1,
            owner: fixture.candidate.helper_owner.clone(),
            name: fixture.candidate.helper.name.clone(),
            descriptor: fixture.candidate.helper.descriptor.clone(),
        }
    }

    fn header(name: &str, descriptor: &str, access_flags: u16, code: bool) -> MemberHeader {
        MemberHeader {
            name: JvmString::from_unicode(name),
            descriptor: JvmString::from_unicode(descriptor),
            access_flags,
            attributes: if code {
                vec![AttributeShell {
                    name: JvmString::from_unicode("Code"),
                    span: ByteSpan::new(0, 0),
                    content_span: ByteSpan::new(0, 0),
                }]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn owns_declaration_matches_the_physical_companion_of_the_handle_kind() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        let owner = fixture.candidate.helper_owner.clone();
        let (name, descriptor) = ("lambda$build$0", "(II)I");
        for (kind, flags) in [(5u8, 0x1002u16), (7, 0x1002), (6, 0x100a)] {
            fixture.candidate.implementation_kind = kind;
            assert!(
                fixture.candidate.owns_declaration(
                    &owner,
                    &header(name, descriptor, flags, true),
                    &[]
                ),
                "kind {kind} owns its private synthetic declaration"
            );
        }
    }

    #[test]
    fn owns_declaration_refuses_every_other_physical_member() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        let owner = fixture.candidate.helper_owner.clone();
        let other_owner = JvmBytes(b"probe/Other".to_vec());
        let (name, descriptor) = ("lambda$build$0", "(II)I");
        let owns =
            |candidate: &ClassSourceLambdaHelperCandidate,
             owner: &JvmBytes,
             header: &MemberHeader| { candidate.owns_declaration(owner, header, &[]) };
        for kind in [5u8, 6, 7] {
            fixture.candidate.implementation_kind = kind;
            let instance = kind != 6;
            let own = if instance { 0x1002 } else { 0x100a };
            let flipped = if instance { 0x100a } else { 0x1002 };
            assert!(
                !owns(
                    &fixture.candidate,
                    &owner,
                    &header(name, descriptor, own, false)
                ),
                "kind {kind}: a member without `Code` is not the companion"
            );
            assert!(
                !owns(
                    &fixture.candidate,
                    &owner,
                    &header(name, descriptor, flipped, true)
                ),
                "kind {kind}: the staticness the handle states is part of the declaration"
            );
            assert!(
                !owns(
                    &fixture.candidate,
                    &owner,
                    &header("other", descriptor, own, true)
                ),
                "kind {kind}: another name"
            );
            assert!(
                !owns(&fixture.candidate, &owner, &header(name, "(I)I", own, true)),
                "kind {kind}: another descriptor"
            );
            assert!(
                !owns(
                    &fixture.candidate,
                    &other_owner,
                    &header(name, descriptor, own, true)
                ),
                "kind {kind}: another owner"
            );
            for flags in [
                own & !crate::facts::ACC_PRIVATE,
                own & !crate::facts::ACC_SYNTHETIC,
            ] {
                assert!(
                    !owns(
                        &fixture.candidate,
                        &owner,
                        &header(name, descriptor, flags, true)
                    ),
                    "kind {kind}: flags {flags:#x} are not private and synthetic"
                );
            }
        }
        fixture.candidate.implementation_kind = 9;
        assert!(!owns(
            &fixture.candidate,
            &owner,
            &header(name, descriptor, 0x1002, true)
        ));
    }

    fn class_attribute(name: &str) -> AttributeShell {
        AttributeShell {
            name: JvmString::from_unicode(name),
            span: ByteSpan::new(0, 0),
            content_span: ByteSpan::new(0, 0),
        }
    }

    #[test]
    fn owns_declaration_keeps_a_kind5_companion_only_outside_every_nest() {
        let mut fixture = fixture(donor_statements(), local("captured"));
        let owner = fixture.candidate.helper_owner.clone();
        let (name, descriptor) = ("lambda$build$0", "(II)I");
        let companion = header(name, descriptor, 0x1002, true);
        fixture.candidate.implementation_kind = 5;
        // A nestmate may call this private member under its physical name; the class's own
        // `this` proves nothing about that inbound use, so the declaration stays physical.
        for nest in ["NestHost", "NestMembers"] {
            assert!(
                !fixture.candidate.owns_declaration(
                    &owner,
                    &companion,
                    &[class_attribute("InnerClasses"), class_attribute(nest)]
                ),
                "{nest:?} on the declaring class keeps the kind 5 companion"
            );
        }
        assert!(fixture.candidate.owns_declaration(
            &owner,
            &companion,
            &[
                class_attribute("InnerClasses"),
                class_attribute("BootstrapMethods")
            ]
        ));
        // The kind 6 and 7 decisions never read the class attributes.
        for (kind, flags) in [(6u8, 0x100a), (7, 0x1002)] {
            fixture.candidate.implementation_kind = kind;
            let companion = header(name, descriptor, flags, true);
            assert!(fixture.candidate.owns_declaration(
                &owner,
                &companion,
                &[class_attribute("NestHost"), class_attribute("NestMembers")]
            ));
        }
    }
}

#[cfg(test)]
mod anonymous_capture_projection_tests {
    use super::*;
    use crate::ast::{Expr, ExprKind, Stmt, StmtKind};
    use jarde_reader::{
        budget::{Budget, CancellationToken, Limits},
        model::{
            ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
            PhysicalMethodId, PhysicalVariant, SnapshotId,
        },
    };
    use std::collections::BTreeMap;

    fn ast(expression_bci: u32, field_name: &str, copies: usize) -> ClassSourceMethodAst {
        let owner = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId("capture-test".to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest("capture-test".to_owned()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        };
        let member = PhysicalMethodId {
            owner,
            name: JvmBytes(b"run".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        let expression = || {
            Expr::direct(
                ExprKind::Field {
                    receiver: Box::new(Expr::direct(ExprKind::Local("this".to_owned()), 2)),
                    name: field_name.to_owned(),
                },
                expression_bci,
            )
        };
        let stmts = (0..copies)
            .map(|_| {
                Stmt::new(
                    StmtKind::Expr(expression()),
                    OriginSet::new(crate::source_map::Origin::direct(expression_bci)),
                )
            })
            .collect();
        let program = build::Program {
            stmts,
            field_increments: BTreeMap::new(),
            statements: copies,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };
        ClassSourceMethodAst {
            projection: std::sync::Arc::new(ClassSourceMethodAstSource {
                program,
                declared_types: None,
                declared_types_cause: None,
                member,
                declaring_class: None,
                parameter_names: Vec::new(),
                parameter_slots: Vec::new(),
                complete_code: false,
                has_exception_handlers: false,
                instruction_count: 0,
                instruction_bcis: Vec::new(),
                instruction_opcodes: Vec::new(),
                call_targets: Vec::new(),
                anonymous_constructor_initializer_bci: None,
                generic_call_init: None,
                instance_field_write_evidence: None,
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(
                    crate::observation::Kind::MethodAstSource,
                ),
            }),
        }
    }

    fn read(ast: &ClassSourceMethodAst, bci: u32, field_name: &str) -> CapturedOuterReadInput {
        CapturedOuterReadInput {
            method: ast.projection.member.clone(),
            read_bci: bci,
            field_owner: jarde_reader::model::JvmBytes::from_unicode("Inner$1"),
            field_name: jarde_reader::model::JvmBytes::from_unicode(field_name),
            field_descriptor: jarde_reader::model::JvmBytes::from_unicode("LInner;"),
            outer_internal_name: jarde_reader::model::JvmBytes::from_unicode("Inner"),
            outer_source_name: "Inner".to_owned(),
            constructor: PhysicalMethodId {
                owner: ast.projection.member.owner.clone(),
                name: JvmBytes(b"<init>".to_vec()),
                descriptor: JvmBytes(b"(LInner;)V".to_vec()),
            },
            constructor_write_bci: 2,
        }
    }

    fn test_budget() -> Budget {
        Budget::new(Limits {
            ir_items: 100,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    #[test]
    fn exact_same_run_capture_read_projects_and_preserves_its_bci() {
        let ast = ast(12, "this$0", 1);
        let proof = read(&ast, 12, "this$0");
        let mut budget = test_budget();
        let projected = project_class_source_captured_outer_reads(&ast, &[proof], &mut budget)
            .unwrap()
            .expect("one exact field expression projects");
        assert!(matches!(
            projected.projection.program.stmts[0].kind,
            StmtKind::Expr(Expr { kind: ExprKind::QualifiedThis { ref qualifier }, .. }) if qualifier == "Inner"
        ));
        assert_eq!(
            projected.projection.program.stmts[0].origin.primary().bci(),
            12
        );
    }

    #[test]
    fn duplicate_or_wrong_capture_ast_matches_refuse_the_whole_projection() {
        let duplicate = ast(12, "this$0", 2);
        let proof = read(&duplicate, 12, "this$0");
        let mut budget = test_budget();
        assert!(
            project_class_source_captured_outer_reads(&duplicate, &[proof], &mut budget)
                .unwrap()
                .is_none()
        );

        let mismatch = ast(12, "other", 1);
        let proof = read(&mismatch, 12, "this$0");
        let mut budget = test_budget();
        assert!(
            project_class_source_captured_outer_reads(&mismatch, &[proof], &mut budget)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn ast_walk_budget_and_cancellation_stop_before_returning_a_projection() {
        let ast = ast(12, "this$0", 1);
        let proof = read(&ast, 12, "this$0");
        let mut limits = test_budget().limits().clone();
        limits.ir_items = 1; // the handoff fits, but charging the whole AST before clone does not
        let mut bounded = Budget::new(limits);
        assert!(matches!(
            project_class_source_captured_outer_reads(
                &ast,
                std::slice::from_ref(&proof),
                &mut bounded
            ),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                ..
            })
        ));
        assert!(matches!(
            ast.projection.program.stmts[0].kind,
            StmtKind::Expr(Expr {
                kind: ExprKind::Field { .. },
                ..
            })
        ));

        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(test_budget().limits().clone(), token);
        assert!(matches!(
            project_class_source_captured_outer_reads(&ast, &[proof], &mut cancelled),
            Err(crate::stop::StopReason::Cancelled { .. })
        ));
        assert!(matches!(
            ast.projection.program.stmts[0].kind,
            StmtKind::Expr(Expr {
                kind: ExprKind::Field { .. },
                ..
            })
        ));
    }
}

#[cfg(test)]
mod raw_receiver_site_budget_tests {
    use super::*;
    use crate::ast::{AssignOp, Expr, ExprKind, Stmt, StmtKind};
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_jvm::method_ir::Definition;
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{Budget, CancellationToken, Limits};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };
    use std::collections::{BTreeMap, BTreeSet};

    const CLASS: &[u8] = include_bytes!(
        "../../../tests/fixtures/raw-receiver-field-selection/SyntheticAccessorGuard.class"
    );
    const WRITE_BCI: u32 = 2;

    fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 100,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 10,
            method_bodies: 10,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 16,
            dependency_depth: 8,
            elapsed_millis: u64::MAX,
        }
    }

    fn unpresented_init() -> InitRecord {
        InitRecord {
            bci: None,
            target: None,
            class: None,
            declared: None,
            presented: false,
            refusal: None,
        }
    }

    #[test]
    fn receiver_collector_stops_at_its_ast_scan_budget_and_cancellation() {
        let mut setup_budget = Budget::new(limits());
        let snapshot =
            ArtifactSnapshot::open(ArtifactInput::bytes(CLASS.to_vec()), &mut setup_budget)
                .expect("the existing field-write fixture opens");
        let method = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: snapshot.id().clone(),
                },
                class_bytes: ClassBytesId {
                    digest: Digest(blake3::hash(CLASS).to_hex().to_string()),
                    length: u64::try_from(CLASS.len()).expect("fixture length fits"),
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"access$set".to_vec()),
            descriptor: JvmBytes(b"(LSyntheticAccessorGuard;Ljava/lang/Object;)V".to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_owned()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let analysis = analyze_method_ir(
            std::slice::from_ref(&snapshot),
            &MethodAnalysisRequest {
                environment: ResolutionEnvironment {
                    runtime: RuntimeView {
                        physical: PhysicalView {
                            snapshot: snapshot.id().clone(),
                            scope: PhysicalScope::SnapshotAll,
                        },
                        profile: RuntimeProfile {
                            java_release: 8,
                            multi_release: MultiReleasePolicy::Disabled,
                            layout: LayoutMode::Generic,
                        },
                        load_domain: domain.clone(),
                    },
                    domains: vec![domain],
                    providers: Vec::new(),
                },
                method,
                stages: AnalysisStage::ALL.to_vec(),
            },
            &mut setup_budget,
        )
        .expect("the existing field-write method analyzes");
        let facts = crate::facts::RecoveryFacts::new(
            crate::facts::MethodFacts::new(
                "access$set",
                "(LSyntheticAccessorGuard;Ljava/lang/Object;)V",
                2,
            )
            .with_access_flags(0x0009)
            .with_declaring_class(crate::facts::DeclaringClass::new(
                "SyntheticAccessorGuard",
                0x1031,
            )),
        );
        let request = RecoveryRequest::new(
            analysis.ir(),
            &facts,
            crate::pass::JAVA_8,
            jarde_reader::view::RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: jarde_reader::view::LayoutMode::Generic,
            },
        );
        let ir = request.ir;
        let ssa = ir.ssa().expect("the analyzed method has SSA");
        let canonical = ir.canonical().expect("the analyzed method has a CFG");
        let code = ir.code().expect("the analyzed method has code facts");
        let operations = Operations::of(code, ir.constant_pool());
        let declaring = request
            .facts
            .method()
            .declaring_class()
            .expect("the test supplies declaring-class facts");
        let element_receiver_type = |value| build::element_receiver_type(ssa, &operations, value);
        let fields = field::plan(
            ssa,
            &operations,
            &element_receiver_type,
            field::FieldPlanContext {
                declaring: Some(declaring),
                method_name: b"access$set",
                method_descriptor: b"(LSyntheticAccessorGuard;Ljava/lang/Object;)V",
                class_fields: ir.class_fields(),
                superclass_writes: &[],
                declared_types: None,
            },
            &mut setup_budget,
        )
        .expect("the fixture's own field write is claimed");
        let shape = fields
            .claim(WRITE_BCI)
            .map(|(_, shape)| shape)
            .expect("the fixture's putfield is at BCI 2");
        let receiver_value = shape.receiver.expect("putfield has an instance receiver");
        let Definition::Instruction {
            bci: receiver_bci, ..
        } = ssa.value(receiver_value).def()
        else {
            panic!("the fixture receiver is loaded from a local");
        };
        let origin = |bci| OriginSet::new(crate::source_map::Origin::direct(bci));
        let presented = BTreeSet::from([WRITE_BCI]);
        let frames = ir.frames().expect("the analyzed method has frames");
        let regions: [crate::region::Region; 0] = [];
        let reuse = crate::reuse::plan(
            ssa,
            canonical,
            &operations,
            &regions,
            crate::reuse::ReuseSlotInputs {
                slots: u16::try_from(frames.locals_slots()).expect("fixture slots fit"),
                parameters: facts.method().parameters(),
                debug: facts.debug_locals(),
                resources: &build::resource_slots(&regions),
            },
            &mut setup_budget,
        )
        .expect("the fixture's local reuse plan is complete");
        let names = NameTable::build_with_reserved(
            facts.method().parameters(),
            u16::try_from(frames.locals_slots()).expect("fixture slots fit"),
            reuse.evidence(),
            &BTreeSet::new(),
        );
        let receiver_name = names
            .whole(0)
            .expect("static formal slot 0 has one rendered name")
            .text()
            .to_owned();
        let program = build::Program {
            stmts: vec![Stmt::new(
                StmtKind::FieldAssign {
                    receiver: Some(Expr::new(
                        ExprKind::Local(receiver_name),
                        origin(*receiver_bci),
                    )),
                    name: "value".to_owned(),
                    op: AssignOp::Assign,
                    value: Expr::direct(ExprKind::Boolean(true), WRITE_BCI - 1),
                },
                origin(WRITE_BCI),
            )],
            field_increments: BTreeMap::new(),
            statements: 1,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };

        let init = unpresented_init();
        let base_input = FieldReceiverSitesInput {
            program: &program,
            fields: &fields,
            presented: &presented,
            request: &request,
            names: &names,
            reuse: &reuse,
            init_record: &init,
            operations: &operations,
            ssa,
        };
        let mut successful = Budget::new(limits());
        let (receivers, accessors) = same_class_field_receiver_sites(base_input, &mut successful)
            .expect("the actual candidate reaches and completes the collector");
        assert!(accessors.is_empty());
        assert_eq!(receivers.len(), 1);
        assert_eq!(receivers[0].bci, WRITE_BCI);
        assert_eq!(
            receivers[0].source,
            ClassSourceFieldReceiverSource::Parameter { slot: 0 }
        );

        let mut duplicate_site = program.clone();
        duplicate_site.stmts.push(program.stmts[0].clone());
        let (receivers, _) = same_class_field_receiver_sites(
            FieldReceiverSitesInput {
                program: &duplicate_site,
                ..base_input
            },
            &mut Budget::new(limits()),
        )
        .expect("a duplicated AST receipt is rejected as ambiguous");
        assert!(receivers.is_empty());

        let mut wrong_receiver_origin = program.clone();
        let StmtKind::FieldAssign {
            receiver: Some(receiver),
            ..
        } = &mut wrong_receiver_origin.stmts[0].kind
        else {
            unreachable!("the test builds a field assignment");
        };
        receiver.origin = origin(WRITE_BCI - 1);
        let (receivers, _) = same_class_field_receiver_sites(
            FieldReceiverSitesInput {
                program: &wrong_receiver_origin,
                ..base_input
            },
            &mut Budget::new(limits()),
        )
        .expect("a receiver from another load site is not a fact");
        assert!(receivers.is_empty());

        let instruction_count: usize = ssa
            .blocks()
            .iter()
            .map(|block| block.instructions().len())
            .sum();
        let mut constrained_limits = limits();
        constrained_limits.ir_items =
            u64::try_from(instruction_count).expect("fixture instruction count fits");
        let mut constrained = Budget::new(constrained_limits);
        let stopped = same_class_field_receiver_sites(base_input, &mut constrained)
            .expect_err("the first AST node is beyond the exact SSA-index budget");
        assert_eq!(
            stopped,
            StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                consumed: u64::try_from(instruction_count).expect("fixture instruction count fits"),
                requested: 1,
                written: 0,
                limit: u64::try_from(instruction_count).expect("fixture instruction count fits"),
                at: Some(WRITE_BCI),
            }
        );

        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(limits(), token);
        let stopped = same_class_field_receiver_sites(base_input, &mut cancelled)
            .expect_err("the real candidate's collector poll propagates cancellation");
        assert_eq!(
            stopped,
            StopReason::Cancelled {
                at: Some(WRITE_BCI)
            }
        );
    }
}

#[cfg(test)]
mod generic_array_return_candidate_tests {
    use super::*;
    use crate::ast::{Expr, ExprKind, StmtKind, Type};
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{Budget, CancellationToken, Limits};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    const JAVAC8: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac8/classes/Main.class"
    );
    const JAVAC23: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac23/classes/Main.class"
    );

    fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 100,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 10,
            method_bodies: 10,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 16,
            dependency_depth: 8,
            elapsed_millis: u64::MAX,
        }
    }

    // This caller-supplied test has no physical platform archive. Header reads therefore report
    // clean absence, allowing the same analyzed operation's Java 8 contract facts to be supplied.
    struct MissingHeaders {
        loader: LoaderId,
    }

    impl crate::source_proof::RecoveryHeaders for MissingHeaders {
        type Error = jarde_reader::error::Error;

        fn caller_loader(&self) -> &LoaderId {
            &self.loader
        }

        fn selected_from(
            &mut self,
            _initiating_loader: &LoaderId,
            _owner: &[u8],
            budget: &mut Budget,
        ) -> std::result::Result<
            crate::source_proof::DependencyResult<crate::source_proof::ReferenceClassHeader>,
            Self::Error,
        > {
            budget.poll()?;
            Ok(crate::source_proof::DependencyResult::Missing)
        }

        fn platform_unprovided(
            &mut self,
            _owner: &[u8],
            budget: &mut Budget,
        ) -> std::result::Result<bool, Self::Error> {
            budget.poll()?;
            Ok(true)
        }
    }

    fn root_array_expression(program: &mut build::Program) -> &mut Expr {
        let StmtKind::Return {
            value: Some(expression),
        } = &mut program.stmts[0].kind
        else {
            panic!("the fixture's complete array method returns a value");
        };
        expression
    }

    #[test]
    fn collection_grid_array_return_is_closed_and_uses_the_exact_allocation_value() {
        for (class_bytes, snapshot_name) in [
            (JAVAC8, "collection-grid-javac8"),
            (JAVAC23, "collection-grid-javac23"),
        ] {
            let mut setup_budget = Budget::new(limits());
            let snapshot = ArtifactSnapshot::open(
                ArtifactInput::bytes(class_bytes.to_vec()),
                &mut setup_budget,
            )
            .expect("the frozen fixture class opens");
            let domain = LoadDomain {
                loader: LoaderId("app".to_owned()),
                parent_loader: None,
                delegation: DelegationPolicy::ParentFirst,
                roots: vec![LoadRoot::StandaloneClass {
                    snapshot: snapshot.id().clone(),
                }],
                module_mode: ModuleMode::ClassPath,
                external_override: RuntimeUncertainty::None,
                runtime_transformation: RuntimeUncertainty::None,
            };
            let method = PhysicalMethodId {
                owner: PhysicalDefinitionId {
                    location: PhysicalClassLocation::StandaloneRoot {
                        snapshot: snapshot.id().clone(),
                    },
                    class_bytes: ClassBytesId {
                        digest: Digest(blake3::hash(class_bytes).to_hex().to_string()),
                        length: u64::try_from(class_bytes.len()).expect("fixture length fits"),
                    },
                    variant: PhysicalVariant::Base,
                },
                name: JvmBytes(b"collectionGridDirect".to_vec()),
                descriptor: JvmBytes(b"()[[Ljava/util/Collection;".to_vec()),
            };
            let analysis_request = MethodAnalysisRequest {
                environment: ResolutionEnvironment {
                    runtime: RuntimeView {
                        physical: PhysicalView {
                            snapshot: snapshot.id().clone(),
                            scope: PhysicalScope::SnapshotAll,
                        },
                        profile: RuntimeProfile {
                            java_release: 8,
                            multi_release: MultiReleasePolicy::Disabled,
                            layout: LayoutMode::Generic,
                        },
                        load_domain: domain.clone(),
                    },
                    domains: vec![domain],
                    providers: Vec::new(),
                },
                method,
                stages: AnalysisStage::ALL.to_vec(),
            };
            let analysis = analyze_method_ir(
                std::slice::from_ref(&snapshot),
                &analysis_request,
                &mut setup_budget,
            )
            .expect("the frozen method analyzes");
            let facts = crate::facts::RecoveryFacts::new(
                crate::facts::MethodFacts::new(
                    "collectionGridDirect",
                    "()[[Ljava/util/Collection;",
                    0,
                )
                .with_access_flags(0x0009)
                .with_declaring_class(crate::facts::DeclaringClass::new("Main", 0x0021)),
            );
            let reference_relations = crate::source_proof::prove_reference_relations(
                &analysis_request,
                analysis.ir(),
                &mut MissingHeaders {
                    loader: analysis_request
                        .environment
                        .runtime
                        .load_domain
                        .loader
                        .clone(),
                },
                &mut setup_budget,
            )
            .expect("the caller test's missing-header relation walk completes");
            let request = RecoveryRequest::new(
                analysis.ir(),
                &facts,
                crate::pass::JAVA_8,
                jarde_reader::view::RuntimeProfile {
                    java_release: 8,
                    multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                    layout: jarde_reader::view::LayoutMode::Generic,
                },
            )
            .with_reference_relations(&reference_relations);
            let mut recovery_budget = Budget::new(limits());
            let recovered = recover_for_class_source(
                &request,
                &mut recovery_budget,
                ClassSourceOptions {
                    prove_generic_return: true,
                    ast_retention: ClassSourceAstRetention::All,
                    ..ClassSourceOptions::default()
                },
                None,
            );
            let expected = GenericReturnCandidate {
                parameters: Vec::new(),
                value: GenericReturnValue::ArrayCreation {
                    array_type: "java.util.Collection[][]".to_owned(),
                    allocation_bci: 1,
                    return_bci: 38,
                },
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
            };
            assert_eq!(
                recovered.candidates.generic_return,
                Some(expected.clone()),
                "{snapshot_name}"
            );
            let program = recovered
                .candidates
                .ast
                .expect("class-source recovery retains the same-run AST")
                .projection
                .program
                .clone();
            let code = request.ir.code().expect("the method has Code");
            let ssa = request.ir.ssa().expect("the method has SSA");
            let operations = Operations::of(code, request.ir.constant_pool());
            let expression = match &program.stmts[0].kind {
                StmtKind::Return {
                    value: Some(expression),
                } => expression,
                _ => panic!("the fixture has one array return"),
            };
            let mut candidate_budget = Budget::new(limits());
            assert_eq!(
                generic_array_creation_return_candidate(
                    &program,
                    expression,
                    ssa,
                    &operations,
                    &request,
                    &mut candidate_budget,
                )
                .expect("the same-run candidate completes"),
                Some(expected),
                "{snapshot_name}"
            );

            let mut missing_initializer = program.clone();
            if let ExprKind::NewArray { initializers, .. } =
                &mut root_array_expression(&mut missing_initializer).kind
            {
                *initializers = None;
            } else {
                unreachable!("the positive is a NewArray expression");
            }
            assert_array_candidate_refuses(&missing_initializer, ssa, &operations, &request);

            let mut wrong_type = program.clone();
            root_array_expression(&mut wrong_type).presented =
                Some(Type::Reference("java.lang.Object[][]".to_owned()));
            assert_array_candidate_refuses(&wrong_type, ssa, &operations, &request);

            let mut wrong_origin = program.clone();
            wrong_origin.stmts[0].origin = OriginSet::new(crate::source_map::Origin::direct(37));
            assert_array_candidate_refuses(&wrong_origin, ssa, &operations, &request);

            let mut omitted_physical_effect = program.clone();
            root_array_expression(&mut omitted_physical_effect).origin =
                OriginSet::new(crate::source_map::Origin::direct(1));
            assert_array_candidate_refuses(&omitted_physical_effect, ssa, &operations, &request);

            let mut ragged = program.clone();
            ragged.ragged = true;
            assert_array_candidate_refuses(&ragged, ssa, &operations, &request);

            let mut multiple_statements = program.clone();
            multiple_statements.stmts.push(program.stmts[0].clone());
            multiple_statements.statements += 1;
            assert_array_candidate_refuses(&multiple_statements, ssa, &operations, &request);

            let mut anchor_budget = Budget::new(limits());
            let mut anchors = std::collections::BTreeSet::new();
            collect_array_return_anchors(
                &program.stmts[0].origin,
                expression,
                &mut anchors,
                &mut anchor_budget,
                0,
            )
            .expect("the real array expression anchor census completes");
            let code_items = u64::try_from(code.instructions.len()).expect("code count fits");
            let flow_prefix = anchor_budget
                .usage()
                .ir_items
                .saturating_add(3) // rank 2 and the first SSA flow value
                .saturating_add(code_items)
                .saturating_add(1); // the first reverse-lookup item, the areturn
            let mut lookup_limits = limits();
            lookup_limits.ir_items = flow_prefix;
            let mut lookup_stopped = Budget::new(lookup_limits);
            assert!(matches!(
                generic_array_creation_return_candidate(
                    &program,
                    expression,
                    ssa,
                    &operations,
                    &request,
                    &mut lookup_stopped,
                ),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::IrItems,
                    at: Some(37),
                    ..
                })
            ));

            let mut exhausted_limits = limits();
            exhausted_limits.ir_items = 0;
            let mut exhausted = Budget::new(exhausted_limits);
            assert!(matches!(
                generic_array_creation_return_candidate(
                    &program,
                    expression,
                    ssa,
                    &operations,
                    &request,
                    &mut exhausted,
                ),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::IrItems,
                    at: Some(1),
                    ..
                })
            ));

            let token = CancellationToken::new();
            token.cancel();
            let mut cancelled = Budget::with_cancellation_token(limits(), token);
            assert_eq!(
                generic_array_creation_return_candidate(
                    &program,
                    expression,
                    ssa,
                    &operations,
                    &request,
                    &mut cancelled,
                ),
                Err(StopReason::Cancelled { at: Some(1) })
            );
        }
    }

    fn assert_array_candidate_refuses(
        program: &build::Program,
        ssa: &SsaTable,
        operations: &Operations,
        request: &RecoveryRequest<'_>,
    ) {
        let StmtKind::Return {
            value: Some(expression),
        } = &program.stmts[0].kind
        else {
            panic!("mutated fixture remains a single return");
        };
        assert_eq!(
            generic_array_creation_return_candidate(
                program,
                expression,
                ssa,
                operations,
                request,
                &mut Budget::new(limits()),
            )
            .expect("a negative shape is an ordinary candidate refusal"),
            None
        );
    }
}

#[cfg(test)]
mod integer_array_name_projection_tests {
    use super::*;
    use crate::ast::{Expr, Stmt};
    use crate::source_map::{Origin, OriginSet};
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant, SnapshotId,
    };
    use std::collections::BTreeMap;

    fn array_ast(element_bcis: &[u32]) -> ClassSourceMethodAst {
        let member = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("integer-array-test".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("integer-array-test".to_owned()),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"values".to_vec()),
            descriptor: JvmBytes(b"()[I".to_vec()),
        };
        let elements = element_bcis
            .iter()
            .map(|bci| {
                Expr::new(
                    ExprKind::Integer(7),
                    OriginSet::new(Origin::direct(*bci).in_method(&member)),
                )
            })
            .collect();
        let array = Expr::new(
            ExprKind::NewArray {
                element: Type::Int,
                lengths: Vec::new(),
                initializers: Some(elements),
                total_dimensions: 1,
            },
            OriginSet::new(Origin::direct(0).in_method(&member)),
        );
        let statement = Stmt::new(
            StmtKind::Return { value: Some(array) },
            OriginSet::new(Origin::direct(0).in_method(&member)),
        );
        let program = build::Program {
            stmts: vec![statement],
            field_increments: BTreeMap::new(),
            statements: 1,
            ragged: false,
            lambdas: Vec::new(),
            accessors: Vec::new(),
            array_constructor_sites: Vec::new(),
            lambda_refusals: Vec::new(),
            accessor_refusals: Vec::new(),
            lambdas_presented: 0,
            accessors_presented: 0,
        };
        ClassSourceMethodAst {
            projection: std::sync::Arc::new(ClassSourceMethodAstSource {
                program,
                declared_types: None,
                declared_types_cause: None,
                member,
                declaring_class: None,
                parameter_names: Vec::new(),
                parameter_slots: Vec::new(),
                complete_code: true,
                has_exception_handlers: false,
                instruction_count: element_bcis.len() + 1,
                instruction_bcis: std::iter::once(0)
                    .chain(element_bcis.iter().copied())
                    .collect(),
                instruction_opcodes: std::iter::once((0, 0xb1))
                    .chain(element_bcis.iter().copied().map(|bci| (bci, 0xb1)))
                    .collect(),
                call_targets: Vec::new(),
                anonymous_constructor_initializer_bci: None,
                generic_call_init: None,
                instance_field_write_evidence: None,
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(
                    crate::observation::Kind::MethodAstSource,
                ),
            }),
        }
    }

    fn budget() -> Budget {
        Budget::new(Limits {
            ir_items: 1 << 20,
            analysis_steps: 1 << 20,
            output_bytes: 1 << 20,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    fn try_array_ast(resource_names: &[&str], catch_names: &[&str]) -> ClassSourceMethodAst {
        let mut ast = array_ast(&[3]);
        let source = std::sync::Arc::make_mut(&mut ast.projection);
        let returned = source
            .program
            .stmts
            .pop()
            .expect("array fixture has a return");
        let resources = resource_names
            .iter()
            .enumerate()
            .map(|(index, name)| crate::ast::ResourceDecl {
                ty: Type::Int,
                name: (*name).to_owned(),
                value: Expr::new(
                    ExprKind::Integer(index as i64),
                    OriginSet::new(Origin::direct(0).in_method(&source.member)),
                ),
            })
            .collect();
        let catches = catch_names
            .iter()
            .map(|name| crate::ast::CatchClause {
                ty: "java.lang.Exception".to_owned(),
                name: (*name).to_owned(),
                body: Vec::new(),
            })
            .collect();
        source.program.stmts.push(Stmt::new(
            StmtKind::Try {
                resources,
                catches,
                body: vec![returned],
                finally_body: None,
            },
            OriginSet::new(Origin::direct(0).in_method(&source.member)),
        ));
        source.program.statements = 2;
        ast
    }

    fn named_candidate(name: &str) -> IntegerConstantName {
        IntegerConstantName {
            value: 7,
            name: name.to_owned(),
        }
    }

    #[test]
    fn array_try_resource_and_catch_names_are_charged_before_occupying_them() {
        let many_catches: Vec<String> = (0..16).map(|index| format!("catch{index}")).collect();
        let catch_names: Vec<_> = many_catches.iter().map(String::as_str).collect();
        let catches_ast = try_array_ast(&[], &catch_names);

        // Without name scanning, this fixture's complete IR bill is eight items: the initial
        // list, the Try/return statements, one candidate, and four program nodes. Six catch
        // names consume the remaining allowance, so the seventh must stop before its clone.
        let mut catch_ir_limited = Budget::new(Limits {
            ir_items: 8,
            analysis_steps: 64,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            project_class_source_integer_constants(
                &catches_ast,
                &[named_candidate("catch0")],
                false,
                true,
                &mut catch_ir_limited,
            ),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                at: Some(0),
                written: 0,
                limit: 8,
                ..
            })
        ));
        assert_eq!(catch_ir_limited.usage().ir_items, 8);
        assert_eq!(catch_ir_limited.usage().analysis_steps, 8);

        // The Try node and six catch records fit; analysis must stop at the seventh record.
        let mut catch_analysis_limited = Budget::new(Limits {
            ir_items: 32,
            analysis_steps: 7,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            project_class_source_integer_constants(
                &catches_ast,
                &[named_candidate("catch0")],
                false,
                true,
                &mut catch_analysis_limited,
            ),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                at: Some(0),
                written: 0,
                limit: 7,
                ..
            })
        ));
        assert_eq!(catch_analysis_limited.usage().analysis_steps, 7);
        assert_eq!(catch_analysis_limited.usage().ir_items, 8);

        let resource_ast = try_array_ast(&["resource0"], &[]);
        let mut resource_limited = Budget::new(Limits {
            ir_items: 2,
            analysis_steps: 2,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            project_class_source_integer_constants(
                &resource_ast,
                &[named_candidate("resource0")],
                false,
                true,
                &mut resource_limited,
            ),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                at: Some(0),
                written: 0,
                limit: 2,
                ..
            })
        ));
        assert_eq!(resource_limited.usage().ir_items, 2);
        assert_eq!(resource_limited.usage().analysis_steps, 2);

        let mut sufficient = budget();
        assert!(
            project_class_source_integer_constants(
                &catches_ast,
                &[named_candidate("catch0")],
                false,
                true,
                &mut sufficient,
            )
            .unwrap()
            .is_none()
        );
        let mut sufficient = budget();
        assert!(
            project_class_source_integer_constants(
                &resource_ast,
                &[named_candidate("resource0")],
                false,
                true,
                &mut sufficient,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn array_leaf_ranges_are_exact_and_same_bci_ambiguity_refuses() {
        let candidate = IntegerConstantName {
            value: 7,
            name: "VALUE".to_owned(),
        };
        let mut distinct_budget = budget();
        let (body, uses, original_body) = project_class_source_integer_constants(
            &array_ast(&[3, 6]),
            std::slice::from_ref(&candidate),
            false,
            true,
            &mut distinct_budget,
        )
        .unwrap()
        .expect("two direct int elements should project");
        let ranges: Vec<_> = uses
            .iter()
            .filter_map(|use_site| use_site.body_range.as_ref())
            .collect();
        assert!(original_body.is_some());
        assert_eq!(ranges.len(), 2);
        assert_ne!(ranges[0], ranges[1]);
        assert!(
            ranges
                .iter()
                .all(|range| body.get((*range).clone()) == Some("VALUE"))
        );

        let mut ambiguous_budget = budget();
        assert!(
            project_class_source_integer_constants(
                &array_ast(&[3, 3]),
                &[candidate],
                false,
                true,
                &mut ambiguous_budget,
            )
            .unwrap()
            .is_none()
        );
    }
}

#[cfg(test)]
mod method_name_budget_tests {
    use super::*;
    use crate::names::SlotEvidence;
    use jarde_reader::budget::{Budget, BudgetDimension, Limits};
    use jarde_reader::model::JvmBytes;
    use std::collections::BTreeSet;

    #[test]
    fn reserved_collision_chain_stops_during_name_decision_without_a_bci() {
        let evidence = [
            SlotEvidence::Unnamed,
            SlotEvidence::Whole(JvmBytes::from_unicode("arg0")),
        ];
        let reserved = BTreeSet::from(["arg0".to_owned(), "arg0_2".to_owned()]);
        let mut budget = Budget::new(Limits {
            ir_items: 5,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });

        let stopped = decide_method_names(2, 2, &evidence, false, reserved, &mut budget);
        assert!(matches!(
            stopped,
            Err(StopReason::Budget {
                dimension: BudgetDimension::IrItems,
                limit: 5,
                consumed: 5,
                requested: 1,
                at: None,
                ..
            })
        ));
        assert_eq!(budget.usage().ir_items, 5);
    }
}
