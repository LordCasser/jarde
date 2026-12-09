//! Class-source recovery sidecar data models and projection helpers owned by `jarde-java`.
//!
//! These types carry bounded same-run candidates and AST handoffs between method recovery and
//! class-unit projections; none are part of the public serialized `RecoveryReport` schema.

use std::ops::Range;
use std::sync::Arc;

use jarde_jvm::method_ir::ValueId;
use jarde_reader::budget::Budget;
use jarde_reader::model::{JvmBytes, PhysicalDefinitionId, PhysicalMethodId};

use crate::ast::{AssignOp, ConstructorTarget, Expr, Stmt};
use crate::bridge::{BridgeParameterCast, BridgeRefusal};
use crate::enumswitch::{EnumSwitchProjectionSource, IndexCall, TableRead};
use crate::facts::CallTarget;
use crate::init::InitRecord;
use crate::report::{
    ClassSourceArrayConstructorCandidate, ClassSourceFieldReceiverSite,
    ClassSourceFieldWriteAccessor, ClassSourceLambdaHelperCandidate, ClassSourceMethodAstSource,
    GenericConstructorFieldWrite, GenericReturnValue, RecoveryReport, ReferenceRelation,
    StaticMemberTargetInput,
};
use crate::source_map::OriginSet;
use crate::stop::StopReason;

/// One reference relation at an exact local access or consuming instruction.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct ReferenceRelationInput {
    pub bci: u32,
    pub source: String,
    pub target: String,
    pub relation: ReferenceRelation,
}

/// Member target assertion supplied by a caller or the Engine's private family assembly.
/// Its construction authenticates no declaration; allocation and effect checks remain site work.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct MemberInnerTargetInput {
    pub definition: PhysicalDefinitionId,
    pub owner: JvmBytes,
    pub outer: JvmBytes,
    pub simple_name: String,
    pub constructor_descriptor: JvmBytes,
    pub capture_field: JvmBytes,
    /// Class and constructor signatures proved the source-level generic member tail.
    pub generic_diamond: bool,
    /// The selected, bidirectionally proved source type path from its top-level enclosing class to
    /// this member. The binary names stay attached so a consumer never splits `$` on its own.
    pub source_type_path: Vec<MemberInnerSourceSegmentInput>,
}

/// A caller-supplied definition and source type path segment.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct MemberInnerSourceSegmentInput {
    pub definition: PhysicalDefinitionId,
    pub binary_name: JvmBytes,
    /// Fully-qualified Java source name through this segment, for example `matrix.Outer.A`.
    pub source_name: String,
    /// The class Signature's proven type parameter count; a raw use has no arguments, while a
    /// parameterized use must provide exactly this many.
    pub type_parameter_count: usize,
    /// The selected enclosing binary name, when this is a member type.
    pub enclosing_binary_name: Option<JvmBytes>,
    /// Whether the member relation is static. A non-static generic member requires its enclosing
    /// type segment to remain explicit in a Signature path.
    pub is_static: bool,
}

/// One field write retained beside a `<clinit>` recovery for the class-source assembler.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassInitializerFieldWrite {
    /// Position among the recovered top-level `<clinit>` statements.
    pub order: usize,
    /// The exact field instruction this statement was built from.
    pub bci: u32,
    /// The constant-pool owner, in internal form.
    pub owner: JvmBytes,
    /// The constant-pool field name.
    pub name: JvmBytes,
    /// The member name the recovery AST wrote for the assignment.
    pub spelled_name: String,
    /// The constant-pool field descriptor.
    pub descriptor: JvmBytes,
    /// Whether this write names a static field.
    pub is_static: bool,
    /// Whether the emitted assignment carries a receiver expression.
    pub has_receiver: bool,
    /// The assignment operator the AST states.
    pub op: AssignOp,
    /// The statement's original source anchors.
    pub source: OriginSet,
    /// The right-hand side as the recovery AST built it, with its own source anchors.
    pub value: Expr,
    /// Every static field read nested in the RHS, each joined to this run's `field@1` claim.
    /// `None` means a field-shaped AST node had no exact read claim in this method's field plan.
    pub field_reads: Option<Vec<ClassInitializerFieldRead>>,
}

/// One static field read inside a class-initializer write's RHS, retained from `field@1`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassInitializerFieldRead {
    /// The field instruction's BCI in this `<clinit>` body.
    pub bci: u32,
    /// The constant-pool owner, in internal form.
    pub owner: JvmBytes,
    /// The constant-pool field name.
    pub name: JvmBytes,
    /// The constant-pool field descriptor.
    pub descriptor: JvmBytes,
    /// Whether this read names a static field.
    pub is_static: bool,
}

/// What occupies one top-level position in a `<clinit>` candidate sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClassInitializerStep {
    /// A statement whose source is a field write proven by `field@1`.
    FieldWrite(Box<ClassInitializerFieldWrite>),
    /// A statement the later all-or-nothing projection must account for separately.
    Other {
        /// Position among the recovered top-level statements.
        order: usize,
        /// The statement's primary bytecode index.
        bci: u32,
        /// Its AST-level class; fallback text itself is never consulted.
        kind: ClassInitializerStatementKind,
    },
}

/// The AST statement classes relevant to an all-or-nothing class initializer projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClassInitializerStatementKind {
    /// A local declaration.
    Declaration,
    /// An assignment to a local.
    LocalAssignment,
    /// An expression statement, commonly a call.
    Expression,
    /// A field-shaped AST statement without a matching claimed write at this BCI.
    UnattributedFieldWrite,
    /// An array element write.
    ArrayWrite,
    /// A constructor invocation.
    ConstructorCall,
    /// A return statement.
    Return,
    /// A throw statement.
    Throw,
    /// A conditional statement.
    Conditional,
    /// A loop statement.
    Loop,
    /// A switch statement.
    Switch,
    /// A try statement.
    Try,
    /// A synchronized statement.
    Synchronized,
    /// A quoted bytecode fallback.
    Fallback,
}

/// The ordered, bounded AST candidates from one `<clinit>()V` recovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassInitializerCandidates {
    /// The physical identity of the member this sequence belongs to, when its read stated it.
    pub member: Option<PhysicalMethodId>,
    /// Whether the same Code facts declare at least one exception-table row. Missing Code facts
    /// conservatively make this true so the class-level proof cannot mistake unknown for none.
    pub has_exception_handlers: bool,
    /// Every top-level statement in original recovery order.
    pub steps: Vec<ClassInitializerStep>,
    /// Same-run AST nodes retained for an exact, bounded enum suffix projection.
    pub statements: Vec<Stmt>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

/// The minimal ordered AST handoff for one enum constructor recovered in this class-source run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassEnumConstructorCandidates {
    pub member: Option<PhysicalMethodId>,
    pub complete: bool,
    pub has_exception_handlers: bool,
    pub steps: Vec<ClassEnumConstructorStep>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

/// One top-level constructor statement and the same-run AST shape the bytecode built.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassEnumConstructorStep {
    pub order: usize,
    pub bci: u32,
    pub source: OriginSet,
    pub kind: ClassEnumConstructorStepKind,
}

/// Only the constructor statement shapes a later bounded proof can consume are retained as AST.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClassEnumConstructorStepKind {
    ConstructorCall {
        target: ConstructorTarget,
        args: Vec<Expr>,
    },
    Expression(Expr),
    FieldWrite {
        field: Option<ClassEnumConstructorField>,
        spelled_name: String,
        receiver: Option<Expr>,
        op: AssignOp,
        value: Box<Expr>,
    },
    Return {
        value: Option<Expr>,
    },
    Other(ClassInitializerStatementKind),
}

/// The physical member identity claimed by `field@1` for one constructor store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassEnumConstructorField {
    pub bci: u32,
    pub owner: JvmBytes,
    pub name: JvmBytes,
    pub descriptor: JvmBytes,
    pub is_static: bool,
}

/// One bounded, same-run bridge verdict for the class-source assembler.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceBridgeCandidate {
    /// The physical method this same-run bridge conclusion belongs to, when the entry stated it.
    pub member: Option<PhysicalMethodId>,
    /// The original declaration flags supplied to the bridge rule.
    pub access_flags: Option<u16>,
    /// Whether the same decoded `Code` facts declare exception handlers.
    pub has_exception_handlers: bool,
    /// The symbolic invocation target proven by the bridge rule, when the shape has one.
    pub target: Option<CallTarget>,
    /// The call instruction's BCI in the bridge body, when the shape has one.
    pub call_bci: Option<u32>,
    /// The redundant return cast's BCI when `bridge@1` owns that cast.
    pub cast_bci: Option<u32>,
    /// The canonical parameter casts, in parameter order, when the shape narrows parameters.
    pub parameter_casts: Vec<BridgeParameterCast>,
    /// Whether the complete body satisfies the pure-forward shape.
    pub pure_forward: bool,
    /// Whether `bridge@1` presented the method as a forward under the supplied flags.
    pub presented: bool,
    /// The `bridge@1` refusal, when the shape or declaration precondition was not met.
    pub refusal: Option<BridgeRefusal>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

/// The same-run facts a class-source adapter may use to seek proof of enum labels.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceEnumSwitchCandidate {
    pub member: Option<PhysicalMethodId>,
    pub table: TableRead,
    pub index: IndexCall,
    pub read_bci: u32,
    pub switch_bci: u32,
    pub selector_value: ValueId,
    pub selector_receiver: ValueId,
    /// The receiver's exact verifier reference type, when the frames name one.
    pub selector_receiver_type: Option<Vec<u8>>,
    pub keys: Vec<i64>,
    pub(crate) projection: Option<Arc<EnumSwitchProjectionSource>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceEnumSwitchFieldUse {
    pub member: Option<PhysicalMethodId>,
    pub bci: u32,
    pub owner: JvmBytes,
    pub name: JvmBytes,
    pub descriptor: JvmBytes,
    pub is_static: bool,
    pub write: bool,
}

/// Opaque same-run AST sidecar for class-source adapters; never serialized as report evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceMethodAst {
    pub(crate) projection: Arc<ClassSourceMethodAstSource>,
}

/// The statement position that produced one proved anonymous allocation site.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnonymousSiteShape {
    /// The allocation is its method's returned expression (a leading local-declaration prologue
    /// may precede the return).
    DirectReturn,
    /// The allocation is the sole initializer of one local variable declaration, at any statement
    /// position of the method body.
    LocalDeclInitializer,
}

/// The complete same-run census, with an explicit marker for allocation opcodes not decoded as
/// `Operation::Allocate` by the existing decoder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnonymousAllocationScan {
    pub complete: bool,
    pub allocations: Vec<AnonymousAllocationCandidate>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

/// One allocation candidate carried to bounded class-source proofs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnonymousAllocationCandidate {
    /// The physical method whose bytecode contains this allocation.
    pub member: PhysicalMethodId,
    /// The allocation instruction's BCI.
    pub head_bci: u32,
    /// The target class in internal form, from the `new` instruction's pool entry.
    pub class: JvmBytes,
    /// Whether the same-run `new@1` plan verified the allocation as a complete construction site.
    /// False includes rejected shapes and allocations owned by another rule.
    pub verified: bool,
    /// Constructor invocation BCI for verified sites.
    pub constructor_bci: Option<u32>,
    /// Ordered producer BCIs of the constructor's arguments for verified sites.
    pub argument_bcis: Vec<u32>,
    /// Constructor arguments that are direct, unmodified entry parameters with no other SSA use.
    /// One `None` means that argument could not be closed to one such parameter.
    pub argument_parameter_slots: Vec<Option<u16>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

/// Parameter slots, rather than rendered text, identify the values in this proof.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenericReturnCandidate {
    pub(crate) parameters: Vec<(u16, String)>,
    pub(crate) value: GenericReturnValue,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

impl GenericReturnCandidate {
    /// Count of unread formal parameter slots when this candidate represents a complete method body.
    pub fn unread_parameter_slot_count(&self) -> Option<usize> {
        match &self.value {
            GenericReturnValue::CompleteBody {
                unread_parameter_slots,
                ..
            } => Some(unread_parameter_slots.len()),
            _ => None,
        }
    }

    /// Whether this candidate proves a direct static member class creation.
    pub fn is_static_member_creation(&self) -> bool {
        matches!(self.value, GenericReturnValue::StaticMemberCreation { .. })
    }

    /// Physical target and allocation/dup/constructor BCIs when this candidate proves a direct
    /// static member class creation.
    pub(crate) fn static_member_creation(
        &self,
    ) -> Option<(&StaticMemberTargetInput, u32, u32, u32)> {
        match &self.value {
            GenericReturnValue::StaticMemberCreation {
                target,
                allocation_bci,
                copy_bci,
                constructor_bci,
            } => Some((
                target.as_ref(),
                *allocation_bci,
                *copy_bci,
                *constructor_bci,
            )),
            _ => None,
        }
    }

    /// Whether this candidate proves a direct non-static member inner class creation.
    pub fn is_member_creation(&self) -> bool {
        matches!(self.value, GenericReturnValue::MemberCreation { .. })
    }
}

/// Parameter slots, rather than rendered text, identify the values this constructor leaves unused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenericConstructorCandidate {
    pub parameters: Vec<(u16, String)>,
    /// Parameter slots forwarded unchanged, in the selected superclass constructor's argument
    /// order.
    pub forwarded_parameter_slots: Vec<u16>,
    /// Direct instance-field writes performed after the proved Object() call.
    pub(crate) field_writes: Vec<GenericConstructorFieldWrite>,
    /// The `init@1` record derived from the same run's prologue decision.
    pub init: InitRecord,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) observation: crate::observation::Token,
}

impl GenericConstructorCandidate {
    /// Whether this constructor candidate proved direct instance-field writes after `super()`.
    pub fn has_field_writes(&self) -> bool {
        !self.field_writes.is_empty()
    }
}

/// A name admitted only for a class-source projection. The physical method report is untouched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IntegerConstantName {
    pub value: i32,
    pub name: String,
}

/// The original method BCI associated with one name written by the projected AST.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IntegerConstantNameUse {
    pub name: String,
    pub bci: u32,
    pub case_label: bool,
    /// Present only for a direct int-array initializer leaf; switch uses retain their old path.
    pub body_range: Option<Range<usize>>,
}

/// A class-source recovery result with its non-serialized same-run sidecars.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceRecovery {
    pub report: RecoveryReport,
    pub candidates: ClassSourceCandidates,
}

/// Same-run candidates owned only by the class-source consumer. No optional evidence lives here.
/// Independent candidates may coexist; `None` means no candidate was proved, not that its
/// consumer was absent. Requests belong to the collector rather than to these output fields.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClassSourceCandidates {
    pub initializer: Option<ClassInitializerCandidates>,
    pub enum_constructor: Option<ClassEnumConstructorCandidates>,
    pub bridge: Option<ClassSourceBridgeCandidate>,
    pub enum_switches: Option<Vec<ClassSourceEnumSwitchCandidate>>,
    pub(crate) array_constructors: Option<Vec<ClassSourceArrayConstructorCandidate>>,
    pub(crate) lambda_helpers: Option<Vec<ClassSourceLambdaHelperCandidate>>,
    pub enum_switch_field_uses: Option<Vec<ClassSourceEnumSwitchFieldUse>>,
    pub generic_return: Option<GenericReturnCandidate>,
    pub generic_constructor: Option<GenericConstructorCandidate>,
    pub anonymous_allocations: Option<AnonymousAllocationScan>,
    pub ast: Option<ClassSourceMethodAst>,
    /// A complete alternative over the same IR, held until its declarations are committed.
    pub declared_ast: Option<ClassSourceMethodAst>,
    pub(crate) field_receivers: Option<Vec<ClassSourceFieldReceiverSite>>,
    pub(crate) field_write_accessors: Option<Vec<ClassSourceFieldWriteAccessor>>,
    /// BCIs of `super(...)` calls lowered via proved direct-superclass `<init>` contracts.
    pub(crate) proved_direct_super_inits: Vec<u32>,
}

impl ClassSourceCandidates {
    /// Accumulates crate-internal class-source candidates across recovered members without
    /// exposing their private element types across the crate boundary.
    pub fn extend_internal_candidates(&mut self, other: &mut Self) {
        if let Some(items) = other.array_constructors.take() {
            self.array_constructors
                .get_or_insert_with(Vec::new)
                .extend(items);
        }
        if let Some(items) = other.lambda_helpers.take() {
            self.lambda_helpers
                .get_or_insert_with(Vec::new)
                .extend(items);
        }
        if let Some(items) = other.field_receivers.take() {
            self.field_receivers
                .get_or_insert_with(Vec::new)
                .extend(items);
        }
        if let Some(items) = other.field_write_accessors.take() {
            self.field_write_accessors
                .get_or_insert_with(Vec::new)
                .extend(items);
        }
    }
}

/// AST retention requested by the class-source consumer. Discovered projections still retain
/// their required AST under `Required`; `GenericCalls` and `All` request broader consumers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ClassSourceAstRetention {
    #[default]
    Required,
    GenericCalls,
    All,
}

/// Class-source consumers of the existing recovery stages, independent of evidence publication.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ClassSourceOptions {
    pub prove_generic_return: bool,
    pub collect_enum_constructor_candidates: bool,
    pub ast_retention: ClassSourceAstRetention,
    pub prove_empty_constructor: bool,
}

/// Emits the member's own retained statements unmodified as the assert projection's baseline.
pub fn class_source_assert_member_current(
    ast: &ClassSourceMethodAst,
    budget: &mut Budget,
) -> Result<String, StopReason> {
    crate::report::class_source_assert_member_current(ast, budget)
}

/// Output of projecting integer switch names and admitted direct int-array initializer leaves.
pub type IntegerConstantProjection = (String, Vec<IntegerConstantNameUse>, Option<String>);

/// Project integer switch names and the admitted direct int-array initializer leaves.
pub fn project_class_source_integer_constants(
    ast: &ClassSourceMethodAst,
    candidates: &[IntegerConstantName],
    returns_int: bool,
    returns_int_array: bool,
    budget: &mut Budget,
) -> Result<Option<IntegerConstantProjection>, StopReason> {
    crate::report::project_class_source_integer_constants(
        ast,
        candidates,
        returns_int,
        returns_int_array,
        budget,
    )
}
