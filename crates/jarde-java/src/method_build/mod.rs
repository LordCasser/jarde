//! ③→④ The AST builder: turns the region tree plus the IR's value flow plus the decoded facts into
//! [`Stmt`]s, without writing a single byte of text.
//!
//! # The rule that keeps this layer honest
//!
//! A statement is built only where every piece of its text is *evidence*:
//!
//! * the shape comes from the region ([`crate::region`]) — a straight run, an `if`, or a fallback;
//! * the operands come from the IR and the decoded operations: a value whose definition is an
//!   instruction is rendered from that instruction's [`Operation`], a value described by a frame
//!   entry or a phi of a local slot is rendered as that local's name (both arms assigned it, so the
//!   join reads it by name), and anything else — a caught exception reference, a stack value no
//!   instruction produced, an operation this subset does not model, a receiver that cannot be
//!   rendered — makes the statement it belongs to a [`StmtKind::Fallback`] that quotes its bytecode.
//!
//! Every `None`, `Err` and `fallback` below is therefore a *stated* one: the artifact says "this BCI
//! is bytecode this layer cannot present" instead of printing a guess, and the report counts it (a
//! run with any fallback is `Mixed`/`Fallback`, never `Java`/`Structured`).
//!
//! # Which instruction becomes a statement
//!
//! * [`Operation::Store`], [`Operation::Invoke`] and [`Operation::Return`] are statements: they are
//!   what the bytecode does to the program's state.
//! * [`Operation::Push`], [`Operation::Load`], [`Operation::Arithmetic`], [`Operation::Shift`], [`Operation::Bitwise`]
//!   and [`Operation::Negate`] are not: they produce a value whose text lands where the value is
//!   consumed, and a load whose value nobody consumes has no Java effect either.
//! * [`Operation::Comparison`] is not: the branch that tests it prints it — as an `if`'s condition
//!   (the *negation* of the jump sense, because use a branch transfers only when its sense holds), or as
//!   part of the quoted bytecode when the region could not be structured.
//! * [`Operation::Other`], and an instruction this run decoded no operation for, are *stated* as
//!   unusable: neither is dropped silently, because a silently dropped instruction is exactly the
//!   failure a presentation must not have.
//!
//! The array instructions of P3 2b are on both sides of that line at once, and the operand decides:
//! an element **write** is a statement of its own (`array[index] = value;`), while a read, a length
//! read and a creation produce a value whose text lands where the value is consumed — with the one
//! question each of them asks of the body, whether some reader really writes that value, because an
//! instruction nothing reads would be an effect silently dropped.

mod cond_expr;
mod loop_transfer;
mod lower;
mod nested_parameter_snapshot;
pub(crate) mod sites;
mod source_local_snapshot;
mod sugar;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use crate::types::locals::*;
#[allow(unused_imports)]
pub(crate) use cond_expr::*;
pub(crate) use loop_transfer::project_dead_loop_transfer_handler;
#[allow(unused_imports)]
pub(crate) use lower::*;
#[allow(unused_imports)]
pub(crate) use sugar::*;

use jarde_reader::model::JvmBytes;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[cfg(test)]
use jarde_jvm::method_ir::SsaUse;
use jarde_jvm::method_ir::{
    CanonicalBlockId, CanonicalCfg, CanonicalEdgeKind, Definition, PhiInput, RefType, Slot,
    SsaInstruction, SsaTable, SsaValue, Value, ValueId,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    BootstrapMethodFacts, CpEntryFacts, DescriptorKind, MethodCodeFacts, cp_class_name,
    descriptor_facts,
};

use self::sites::bridges::{accessor, bridge, field};
use self::sites::concat;
use self::sites::init::init;
use self::sites::lambda::{
    self, LambdaCapture, LambdaForm, LambdaRecord, LambdaRefusal, Reach, Refusal, TypeConversion,
};
use self::sites::switch_map::enumswitch;
use crate::accessor::{AccessorRecord, AccessorRefusal, AccessorShape};
use crate::assignability::array_reference_widens;
#[cfg(test)]
use crate::assignability::{
    java_lang_throwable_widens, platform_array_argument_widens, platform_interface_argument_widens,
    release_reference_argument_widens,
};
use crate::ast::{
    AssignOp, BinaryOp, ConcatPart, ConstructorTarget, Expr, ExprKind, LambdaParam,
    PostfixDirection, ResourceDecl, Stmt, StmtKind, SwitchArm, SwitchLabels, Type,
};
use crate::decode::Operations;
use crate::evidence::Publication;
use crate::facts::{ACC_PRIVATE, ACC_STATIC};
use crate::facts::{
    ArithmeticOp, BitwiseOp, CallTarget, ClassMembers, CompareOp, ConstantValue, DynamicSite,
    FieldAccess, InvokeKind, NumericComparisonOp, Operation, ShiftOp, SpecialValuePresentation,
};
use crate::guard;
use crate::names::{DebugLocal, LocalVariable, NameTable, RenderedName, is_java_identifier};
use crate::pass::{LAMBDA, Precondition, SourceTarget};
use crate::refusal::Gap;
use crate::region::{
    CatchClause, CompoundCondition, CompoundTest, Continuation, FallbackReason, ForHeader,
    LoopForm, Region, SwitchGroup,
};
use crate::reuse;
use crate::source_map::{Origin, OriginSet, Provenance};
use crate::stop::{StopReason, charge, poll};

/// How deep a value expression may nest before the builder refuses it.
///
/// Bytecode nests as deeply as the source expression did, and a source expression is bounded by the
/// source; the bound exists so that a pathological body cannot make this layer recurse without
/// limit. Twenty-four levels is far above what the corpus holds and far below a stack this process
/// cannot afford.
pub(crate) const MAX_VALUE_DEPTH: usize = 24;

/// The method flag that makes a final array parameter a variable-arity declaration (JVMS 4.6).
const ACC_VARARGS: u16 = 0x0080;

/// The statements of one method, in method order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Program {
    /// The body, in method order.
    pub(crate) stmts: Vec<Stmt>,
    /// Proved legacy field updates, retained only to check their final `Return` text.
    pub(crate) field_increments: BTreeMap<u32, LegacyFieldIncrement>,
    /// How many statements the build produced.
    pub(crate) statements: usize,
    /// Whether any statement is a fallback: the run's representation and quality read this.
    pub(crate) ragged: bool,
    /// Every `invokedynamic` site of this body, in BCI order, with what the class states about it
    /// and what this build did with it (P3 2.1). A site is here whether it was presented or refused,
    /// because "which bootstrap was it, and why was it not a lambda" is the question A04 asks and a
    /// record that only listed the presented ones could not answer it.
    ///
    /// What is here is the **decision**, not the owning record: `lambda@1`'s record is materialized
    /// from these sites by [`Program::materialize_lambdas`] after the artifact is committed, and only
    /// when the request selected `RuleDetails` (change `add-demand-driven-core-results`, D3).
    pub(crate) lambdas: Vec<LambdaSite>,
    /// Every synthetic accessor call site of this body, in BCI order, with what the rule read about
    /// its callee and what this build did with it (P3 2.2, A12). As for a lambda, a refusal is part
    /// of the answer: a call that kept the call it had says which link of the verification failed.
    pub(crate) accessors: Vec<AccessorSite>,
    /// Same-run array-constructor helper sites retained for atomic class-source projection.
    pub(crate) array_constructor_sites: Vec<ArrayConstructorSite>,
    /// Every dynamic site this build did not present, with the refusal that says which link failed.
    /// A gap is not the optional evidence: it is what every selection reports about this rule.
    pub(crate) lambda_refusals: Vec<Gap>,
    /// Every accessor call site this build did not present, with the refusal that says which link
    /// failed.
    pub(crate) accessor_refusals: Vec<Gap>,
    /// How many dynamic sites this build presented, and how many accessor call sites. The counts
    /// describe the rule's work over the whole body, so the report states them whatever the request
    /// selected — which is what makes the summary lines of two selections say the same thing.
    pub(crate) lambdas_presented: u64,
    pub(crate) accessors_presented: u64,
}

/// A proved, class-source-only array constructor site before class-wide use census.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArrayConstructorSite {
    /// These anchors join the implementation handle in this same run's immutable IR.
    pub(crate) use_site: u32,
    pub(crate) site_cp: u16,
    pub(crate) array_type: String,
    pub(crate) target_type: String,
}

/// The two real field instructions behind a legacy `Local("field++")` return.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LegacyFieldIncrement {
    pub(crate) read: u32,
    pub(crate) write: u32,
    pub(crate) returns: u32,
}

/// One dynamic site's decision, as this build made it (change `add-demand-driven-core-results`, D3).
///
/// This is the **plan** side of `lambda@1`'s record: the site's own coordinates, the rule's verdict
/// (the bootstrap evidence, the form it took and the refusal when it did not) and the captures the
/// record states. No [`LambdaRecord`] is built while the body is decided; the records are written
/// from these sites by [`Program::materialize_lambdas`], one per charge, after the artifact is
/// committed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LambdaSite {
    /// The BCI of the `invokedynamic` instruction.
    pub(crate) use_site: u32,
    /// The constant-pool index of the site's own `InvokeDynamic` entry.
    pub(crate) site_cp: u16,
    /// The `BootstrapMethods` entry the site names.
    pub(crate) bootstrap_index: u16,
    /// The name the site presents.
    pub(crate) sam_name: jarde_reader::model::JvmBytes,
    /// The descriptor the site presents.
    pub(crate) sam_descriptor: jarde_reader::model::JvmBytes,
    /// The bootstrap evidence the rule read.
    pub(crate) evidence: lambda::Evidence,
    /// Which writing the site took; `None` when it was refused.
    pub(crate) form: Option<LambdaForm>,
    /// The class-source target and both conversion stages selected this exact reference.
    pub(crate) typed_reference: bool,
    /// Why the site was not presented, when it was not.
    pub(crate) refusal: Option<LambdaRefusal>,
    /// Every value the site captures, in the order the instruction reads it off the stack.
    pub(crate) captures: Vec<LambdaCapture>,
    /// The same-run method envelope for a physical name still awaiting class projection.
    /// Shared only by such sites; this is core refusal provenance, not optional evidence.
    pub(crate) unclosed_body_bcis: Option<std::sync::Arc<[u32]>>,
}

impl LambdaSite {
    /// Every driver BCI this site states: its own instruction and every capture it reads. The
    /// positions a driver range selects on — the site is kept or dropped as a unit with them, and
    /// the captures a kept site states are part of its own closure.
    fn positions(&self) -> Vec<u32> {
        let mut positions = vec![self.use_site];
        positions.extend(self.captures.iter().filter_map(|capture| capture.bci));
        positions
    }

    /// The owning record, built here and only here.
    fn record(&self) -> LambdaRecord {
        crate::demand_counts::record_built(crate::evidence::RecoveryEvidenceKind::RuleDetails);
        LambdaRecord {
            use_site: self.use_site,
            site_cp: self.site_cp,
            bootstrap_index: self.bootstrap_index,
            bootstrap: self.evidence.bootstrap.clone(),
            bootstrap_arguments: self.evidence.bootstrap_arguments,
            sam_name: crate::facts::display_jvm_bytes(&self.sam_name),
            sam_descriptor: crate::facts::display_jvm_bytes(&self.sam_descriptor),
            raw_sam_name: self.sam_name.clone(),
            raw_sam_descriptor: self.sam_descriptor.clone(),
            raw_sam_method_type: self.evidence.sam_method_type.clone(),
            raw_instantiated_method_type: self.evidence.instantiated_method_type.clone(),
            sam_method_type: self
                .evidence
                .sam_method_type
                .as_ref()
                .map(crate::facts::display_jvm_bytes),
            instantiated_method_type: self
                .evidence
                .instantiated_method_type
                .as_ref()
                .map(crate::facts::display_jvm_bytes),
            implementation: self
                .evidence
                .implementation
                .as_ref()
                .map(lambda::Member::diagnostic),
            captures: self.captures.clone(),
            form: self.form,
            refusal: self.refusal.clone(),
        }
    }
}

/// One synthetic accessor call site's decision, as this build made it (change
/// `add-demand-driven-core-results`, D3).
///
/// This is the **plan** side of `accessor@1`'s record: what the rule read about the call site and
/// its callee, whether the call site was presented, and the refusal when it was not. No
/// [`AccessorRecord`] is built while the body is decided; the records are written from these sites
/// by [`Program::materialize_accessors`] after the artifact is committed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AccessorSite {
    /// The BCI of the call site in the presented body.
    pub(crate) call_site: u32,
    /// What the rule read about the call site and the callee it names.
    pub(crate) evidence: accessor::Evidence,
    /// Whether the call site was presented as the field access it forwards.
    pub(crate) presented: bool,
    /// Why it was not, when it was not.
    pub(crate) refusal: Option<AccessorRefusal>,
}

impl AccessorSite {
    /// The owning record, built here and only here.
    fn record(&self) -> AccessorRecord {
        crate::demand_counts::record_built(crate::evidence::RecoveryEvidenceKind::RuleDetails);
        AccessorRecord::of(
            self.call_site,
            &self.evidence,
            self.presented,
            self.refusal.clone(),
        )
    }
}

impl Program {
    /// The owning records `lambda@1` publishes under `publication`, in BCI order, within the phase's
    /// remaining allowance.
    ///
    /// The rules ran when the body was built; what the selection decides is which records exist. A
    /// site whose own positions are outside the selected driver range is not built at all — a
    /// callee's bytecode index is never one of these positions, so a range of the driver body never
    /// selects a site by a callee's BCI — and a site the phase cannot pay for ends the category with
    /// the prefix it already built.
    pub(crate) fn materialize_lambdas(
        &self,
        publication: Publication,
        phase: &mut crate::evidence::EvidencePhase,
        budget: &mut Budget,
    ) -> (Vec<LambdaRecord>, crate::evidence::Materialized) {
        phase.materialize(
            budget,
            self.lambdas
                .iter()
                .filter(|site| publication.publishes(&site.positions())),
            LambdaSite::record,
        )
    }

    /// The owning records `accessor@1` publishes under `publication`, in BCI order, within the
    /// phase's remaining allowance.
    pub(crate) fn materialize_accessors(
        &self,
        publication: Publication,
        phase: &mut crate::evidence::EvidencePhase,
        budget: &mut Budget,
    ) -> (Vec<AccessorRecord>, crate::evidence::Materialized) {
        phase.materialize(
            budget,
            self.accessors
                .iter()
                .filter(|site| publication.publishes(&[site.call_site])),
            AccessorSite::record,
        )
    }
}

/// The facts of one run the build reads beside the regions and the region tree's own inputs.
///
/// These are the payload's own decode facts (the class's pool and its bootstrap table, the profile
/// whose rule set the run admits) plus the names table the statements are written with. They travel
/// as one value because every one of them is *the same run's*, and a builder that took them one by
/// one could be handed two of something.
pub(crate) struct Inputs<'a> {
    /// The decoded prefix from which this run's canonical graph was built.
    pub(crate) code: &'a MethodCodeFacts,
    /// The class's constant pool, as the same header read decoded it.
    pub(crate) pool: &'a [CpEntryFacts],
    /// The class's `BootstrapMethods` table, as the same read decoded it.
    pub(crate) bootstrap: &'a [BootstrapMethodFacts],
    /// The profile this run presents under: the gate the `lambda@1` rule is admitted through.
    pub(crate) profile: SourceTarget,
    /// A whole-body type-switch certificate from the same method IR as the regions.
    pub(crate) type_switch: Option<&'a crate::typeswitch::BodyProof>,
    pub(crate) runtime_release: u16,
    /// How many local slots the method's parameters occupy, `this` included when the caller
    /// counted it: the slots below this one are declared by the signature, not by the body.
    pub(crate) parameters: u16,
    /// Whether slot 0 is the member's receiver, as its own declaration states.
    pub(crate) has_receiver: bool,
    /// The type each parameter slot holds, as the member's own descriptor states it (P3-R5): a
    /// `boolean` parameter and an `int` one share a slot shape, and only this fact tells them apart.
    pub(crate) parameter_types: &'a BTreeMap<u16, Type>,
    /// The type the member's own descriptor **returns**, as the same reading of the same descriptor
    /// states it (`None` for `V`, and for a descriptor this layer cannot read). The frames state one
    /// slot shape for the four int-sized primitives, so this signature fact is what says whether a
    /// `return` in this body presents a boolean — and it is the requirement every other `return` of
    /// the body is written under; the caller derives it where it derives
    /// [`Self::parameter_types`], so that a builder handed this run's facts never reads a second
    /// opinion out of a descriptor itself.
    pub(crate) return_type: Option<Type>,
    pub(crate) method_access_flags: Option<u16>,
    /// The run's same-Code local names and any uniquely matched LVTT signatures.
    pub(crate) debug_locals: &'a [DebugLocal],
    /// The names the presentation decided, in slot order.
    pub(crate) names: &'a NameTable,
    /// The variables each local slot holds (P3 3.4): one per slot unless either disjoint debug
    /// ranges or a proved SSA/CFG lifetime boundary separates its uses. Each segment may or may not
    /// have its own debug name.
    pub(crate) reuse: &'a reuse::Plan,
    /// The concatenation chains of this body, with the shape's own declaration of which
    /// instructions they own (P3 2.2).
    pub(crate) chains: &'a concat::Plan,
    /// The copies of this body whose consumers are field instructions
    /// (`recover-chained-field-assignment`): the chained field assignment's copies and the receiver
    /// copies of the compound assignments whose operator the update rule does not present. Proved
    /// before the concatenation rule because that rule admits the instance a receiver copy carries
    /// through a chain.
    pub(crate) field_copies: &'a FieldCopies,
    /// The class's other members, as the caller read them: the only evidence a synthetic accessor
    /// call site can be decided from (P3 2.2, A12).
    pub(crate) members: Option<&'a ClassMembers>,
    /// The selected class-source member targets whose proved paths may spell nested owners in this
    /// run's static calls.
    pub(crate) member_inner_targets: &'a [crate::report::MemberInnerTargetInput],
    pub(crate) typed_functional_target: Option<crate::report::FunctionalTargetInput>,
    /// The exact interface-special targets whose Java source binding the facade proved.
    pub(crate) interface_super_calls: &'a [crate::report::InterfaceSuperCallInput],
    pub(crate) reference_overload_calls: &'a [crate::report::ReferenceOverloadCallInput],
    pub(crate) reference_relations: &'a [crate::report::ReferenceRelationInput],
    pub(crate) declared_types: Option<&'a crate::report::DeclaredGenericTypes>,
    pub(crate) captured_outer_reads: &'a [crate::report::CapturedOuterReadInput],
    pub(crate) outer_super_calls: &'a [crate::report::OuterSuperCallInput],
    pub(crate) direct_super_init_calls: &'a [crate::report::DirectSuperInitCallInput],
    /// The member classes the declaring class's own `InnerClasses` attribute states, in the
    /// dotted spelling the presentation compares with (`A12$Nested`, `p.A$B$C`). The fact that
    /// separates a class literal of a really-nested class from one of a top-level `$` name: the
    /// structural-reflection refusal below fires only for the former.
    pub(crate) source_names: crate::names::SourceClassNames<'a>,
    /// Whether this presentation keeps member classes pool-spelled (no fold will rewrite them to
    /// source nesting): under it even a direct member's literal is refused in the structural
    /// reads, because its text is a top-level class however the run proves the relation.
    pub(crate) pool_spelled_members: bool,
    pub(crate) physical_method: Option<&'a jarde_reader::model::PhysicalMethodId>,
    /// The class that declares this member, in the class file's own internal form
    /// (`java/lang/Integer`), as the run's own member declaration states it.
    ///
    /// This is the class a static call's pool owner is compared against: a call to **this** class
    /// is written with the member's bare name (`own(arg0)`), and a call to any other class is
    /// written with that class (`java.lang.Integer.valueOf(arg0)`, P3 4.4). A run that states no
    /// declaration cannot tell the two apart, and qualifies nothing.
    pub(crate) declaring_class: Option<&'a str>,
    /// The direct superclass from the same class header as the decoded body.
    pub(crate) direct_super_class: Option<&'a jarde_reader::model::JvmBytes>,
    /// The direct interfaces from the same class header as the decoded body.
    pub(crate) direct_interfaces: &'a [jarde_reader::model::JvmString],
    /// The current class's member headers from that same class header, when available.
    pub(crate) class_methods: Option<&'a [jarde_reader::classfile::MemberHeader]>,
    /// The current class's field headers from that same class header, when available.
    pub(crate) class_fields: Option<&'a [jarde_reader::classfile::MemberHeader]>,
    pub(crate) class_attributes: Option<&'a [jarde_reader::classfile::AttributeShell]>,
    /// The verdict of the `bridge@1` rule for this very body, when the member is declared a bridge
    /// or its body is the forward a bridge is written as.
    pub(crate) bridge: Option<&'a bridge::Plan>,
    /// The construction sites of this body, with the shape's own declaration of which instructions
    /// they own (P3 2.3, `new@1`).
    pub(crate) sites: &'a init::Sites,
    /// The constructor prologue of this body, when it is an instance initializer (P3 2.3, `init@1`).
    pub(crate) prologues: &'a init::Prologues,
    /// The field accesses this body's instructions were verified to be (P3 2.3, `field@1`).
    pub(crate) fields: &'a field::Plan,
    /// The same array proof already consulted by construction-site verification.
    pub(crate) array_initializers: &'a ArrayInitializers,
    /// The dispatch-table reads this body performs (P3 2.3, `enumswitch@1`).
    pub(crate) enums: &'a enumswitch::Plan,
    /// Whether this presentation may omit a proved array helper and write `T[]::new`. The
    /// class-source assembler leaves this off until it can prove the helper is unused class-wide.
    pub(crate) allow_array_constructor_method_references: bool,
}
