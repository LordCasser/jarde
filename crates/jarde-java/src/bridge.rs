//! The bridge method a compiler generated: which forward this layer may present, and which it must
//! leave as bytecode (P3 2.2, rule `bridge@1`).
//!
//! # What a bridge is, and what makes erasing its cast safe
//!
//! A generic or covariant override gets a second member beside it: the compiler generates one with
//! the **erased** signature that forwards to the real one, and the class declares it as a bridge
//! (`ACC_BRIDGE`, and normally `ACC_SYNTHETIC` too). Its body is the erasure in instructions:
//!
//! ```text
//! [load every parameter slot, in order] ─ invoke T.m(…) ─ [checkcast C] ─ return
//! ```
//!
//! A bridge over a *specialized* override has one more part: the erased signature takes the wider
//! parameters the inherited contract declares, so the forward narrows each one first.
//!
//! ```text
//! [load every parameter slot, in order] ─ [checkcast Pₖ per narrowed parameter, in order] ─
//! invoke T.m(…) ─ [checkcast C] ─ return
//! ```
//!
//! The `checkcast` is the interesting part: a cast **is not** an erasure in general — it can fail,
//! and dropping one changes what the method does. What makes a *return* cast one here is the proof
//! that it *cannot* fail: the value it casts is exactly the value the forwarded invocation
//! returned, and `C` is exactly the type that invocation's own descriptor declares it returns. A
//! value of a declared type is either null or of that type, and a cast on it can neither throw nor
//! change it, so writing the forward without the cast writes the same thing. That proof is per
//! cast, from two pool facts, and it is the only reason this rule ever drops one.
//!
//! A *parameter* cast is never dropped: the value it checks comes from the erased signature, and
//! the check is the narrowing the compiler itself writes before the call. What this rule proves
//! about one is its **canonical form** — each parameter cast, in parameter order, names exactly the
//! type the forwarded invocation's own descriptor declares for that parameter, so the cast is the
//! erasure-driven narrowing the compiler writes for a specialized override and nothing more. A cast
//! to any other type is a check this rule cannot prove the source re-derives, and the run refuses
//! it. The presented text keeps a parameter cast quoted as the check it is; only the class-source
//! assembler decides, separately, that a proved bridge member is hidden for recompilation.
//!
//! # What the rule reads before it looks at a body
//!
//! The **declaration** comes first: whether the member is a bridge is a fact of the class's access
//! flags ([`MethodFacts::is_bridge`]), never an inference from a body that looks like a forward. A
//! member whose body is a forward and whose class did not declare it a bridge keeps its cast quoted
//! like any other operation this subset does not model, and the run records exactly that
//! (`jre_bridge_not_declared`). A run whose facts state no access flags at all cannot decide, and
//! records the declaration it lacks ([`Precondition::Metadata`] for `access_flags`) rather than
//! guessing — this is why the rule declares a metadata precondition at all.
//!
//! # What is presented, and what is refused
//!
//! Every instruction of the body must be one of the four, in that order, with the parameter slots
//! loaded exactly in order and handed to the invocation unchanged — except where the canonical
//! parameter-cast form narrows one to exactly the type the invocation's own descriptor declares.
//! A bridge that also stores, calls twice, computes, casts a *parameter to any other type*, or
//! casts something that is not a parameter is not this shape; the run records the refusal and
//! presents the body the ordinary way, where the instruction it cannot model is quoted. Nothing about the artifact's original facts changes: an `access$…`/bridge call
//! site is still a call in the class file, and the presentation is derived from it, not written
//! back over it.

use jarde_jvm::method_ir::{Slot, SsaInstruction, SsaTable, ValueId};
use jarde_reader::classfile::{DescriptorComponent, DescriptorKind, descriptor_facts};
use jarde_reader::model::JvmBytes;
use serde::Serialize;

use crate::ast::Type;
use crate::build::stack_operands;
use crate::decode::Operations;
use crate::evidence::Publication;
use crate::facts::{ACC_STATIC, CallTarget, InvokeKind, MethodFacts, Operation};
use crate::lambda::parse_method_bytes;
use crate::pass::{BRIDGE, Precondition, RuleVersion};
use crate::refusal::{Gap, Refusal};

/// The pass answerable for every verdict of this module.
pub(crate) const RULE: RuleVersion = BRIDGE.rule();

/// One parameter a canonical parameter-cast bridge narrows before it forwards: the ordinal of the
/// bridge's own parameter (the receiver excluded), the cast's BCI, and the exact internal name the
/// cast checks. The class-source assembler re-checks every one against the source method's own
/// descriptor; the cast itself is never erased, because a check that can fail is semantics.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BridgeParameterCast {
    /// Which of the bridge's own parameters the cast narrows, the receiver not counted.
    pub parameter: u16,
    /// The cast instruction's BCI within the bridge body.
    pub bci: u32,
    /// The exact internal name the cast checks.
    pub ty: JvmBytes,
}

/// One class-level bridge admission result and whether its complete-source projection committed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceBridgeProof {
    /// The physical bridge method whose same-run plan entered this proof.
    pub member: jarde_reader::model::PhysicalMethodId,
    /// The unique source method when all forward and signature premises were established.
    pub target: Option<jarde_reader::model::PhysicalMethodId>,
    /// The invocation BCI retained by the same-run `bridge@1` candidate.
    pub call_bci: Option<u32>,
    /// Whether the bridge may be elided from Java source under the proved inherited contract.
    pub admitted: bool,
    /// Whether the complete source replaced this member's Java declaration with a proof note.
    pub projected: bool,
    /// The first conservative reason the complete proof refused admission.
    pub refusal: Option<String>,
}

/// Prepare the whole class-source bridge projection before its owner charges output and commits.
/// The supplier exposes physical member facts only; Java owns the joins and the source explanation.
#[doc(hidden)]
pub fn stage_class_source_projections<M>(
    proofs: &[ClassSourceBridgeProof],
    methods: &[M],
    method_facts: impl Fn(
        &M,
    ) -> (
        u64,
        &jarde_reader::model::PhysicalMethodId,
        &jarde_reader::model::JvmString,
        &jarde_reader::model::JvmString,
    ),
) -> Option<Vec<(usize, String)>> {
    let mut staged = Vec::new();
    for proof in proofs.iter().filter(|proof| proof.admitted) {
        let target = proof.target.as_ref()?;
        let call_bci = proof.call_bci?;
        let bridge_matches: Vec<_> = methods
            .iter()
            .enumerate()
            .filter(|(_, method)| method_facts(method).1 == &proof.member)
            .collect();
        let [(bridge_index, bridge)] = bridge_matches.as_slice() else {
            return None;
        };
        let target_matches: Vec<_> = methods
            .iter()
            .filter(|method| method_facts(method).1 == target)
            .collect();
        let [target_method] = target_matches.as_slice() else {
            return None;
        };
        let (bridge_record, _, bridge_name, bridge_descriptor) = method_facts(bridge);
        let (target_record, _, target_name, target_descriptor) = method_facts(target_method);
        staged.push((
            *bridge_index,
            format!(
                "// jarde: projected bridge `{}` at physical method record {}: bridge@1 proved a pure call at BCI {} to source declaration `{}` at method record {}; the resolved erased contract lets javac regenerate the bridge",
                crate::source_proof::member_label(bridge_name, bridge_descriptor),
                bridge_record,
                call_bci,
                crate::source_proof::member_label(target_name, target_descriptor),
                target_record,
            ),
        ));
    }
    Some(staged)
}

/// What one body was decided to be, in the terms the builder reads.
///
/// The verdict is the *plan*: what the rule read (`forwarded`/`erased`), whether it presented the
/// body, and the refusal when it did not. The owning [`BridgeRecord`] is built by
/// [`Plan::materialize`] after the artifact is committed, and only when the request selected
/// `RuleDetails`; the verdict itself, and the gap it states, are decided for every selection.
pub(crate) struct Plan {
    /// The BCI of the `checkcast` this rule proved to be the erasure of the forward's return value,
    /// when the bridge has one. That instruction produces no text of its own: the value it casts is
    /// written where the forward wrote it.
    cast: Option<u32>,
    /// The parameter casts of the canonical parameter-cast form, in parameter order. The rule owns
    /// none of them: each is kept, quoted where the bridge is presented.
    parameter_casts: Vec<BridgeParameterCast>,
    /// The verdict every selection reports: whether the body was presented as the forward it is.
    /// The verdict is a decision about the whole body rather than about one position, so a driver
    /// range neither selects nor drops it.
    presented: bool,
    /// Whether the body independently satisfies the bytecode-only pure-forward shape.
    pure_forward: bool,
    /// What the forward was read as, as the record states it.
    forwarded: Option<String>,
    /// The symbolic call identity the verified forward uses, whether or not it has an erasure cast.
    target: Option<CallTarget>,
    /// The BCI of the invocation in a verified forward.
    call_bci: Option<u32>,
    /// What the erased cast was read as, as the record states it.
    erased: Option<String>,
    /// Why the body was not presented as a forward, when it was not.
    refusal: Option<BridgeRefusal>,
}

impl Plan {
    /// Whether this rule owns one instruction: the erased cast, and nothing else.
    pub(crate) fn owns(&self, bci: u32) -> bool {
        self.cast == Some(bci)
    }

    /// Whether the body was presented as the forward it is.
    pub(crate) fn presented(&self) -> bool {
        self.presented
    }

    /// Why it was not, as the gap every selection carries.
    pub(crate) fn refusal(&self) -> Option<Gap> {
        self.refusal
            .as_ref()
            .map(|refusal| Gap::whole(refusal.code, refusal.message.clone()))
    }

    /// Builds the bounded class-source handoff from this same plan, regardless of evidence
    /// selection. No body or text is reread to create it.
    pub(crate) fn class_source_candidate(
        &self,
        member: Option<jarde_reader::model::PhysicalMethodId>,
        access_flags: Option<u16>,
        has_exception_handlers: bool,
        budget: &mut jarde_reader::budget::Budget,
    ) -> Result<ClassSourceBridgeCandidate, crate::stop::StopReason> {
        let owned_items = 1
            + u64::from(member.is_some() as u8)
            + u64::from(self.target.is_some() as u8)
            + u64::from(self.refusal.is_some() as u8)
            + u64::try_from(self.parameter_casts.len()).unwrap_or(u64::MAX);
        crate::stop::charge(
            budget,
            jarde_reader::budget::CountedBudgetDimension::IrItems,
            owned_items,
            self.call_bci,
        )?;
        crate::stop::poll(budget, self.call_bci)?;
        let candidate = ClassSourceBridgeCandidate {
            member,
            access_flags,
            has_exception_handlers,
            target: self.target.clone(),
            call_bci: self.call_bci,
            cast_bci: self.cast,
            parameter_casts: self.parameter_casts.clone(),
            pure_forward: self.pure_forward,
            presented: self.presented,
            refusal: self.refusal.clone(),
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
        };
        crate::stop::poll(budget, self.call_bci)?;
        Ok(candidate)
    }

    /// Read-only proof-obligation draft derived from this plan's already-decided verdict (JV-D).
    pub(crate) fn proof_obligation(&self) -> crate::proof_obligation::ProofObligationDraft {
        let positions = self.call_bci.into_iter().chain(self.cast).collect();
        if self.presented {
            crate::proof_obligation::ProofObligationDraft::proved(
                RULE,
                self.call_bci,
                positions,
                match &self.forwarded {
                    Some(target) => format!("verified bridge forward to {target}"),
                    None => "verified bridge method forward".to_owned(),
                },
            )
        } else if let Some(refusal) = &self.refusal {
            crate::proof_obligation::ProofObligationDraft::unproved(
                RULE,
                self.call_bci,
                positions,
                refusal.code,
                refusal.message.clone(),
            )
        } else {
            crate::proof_obligation::ProofObligationDraft::unproved(
                RULE,
                self.call_bci,
                positions,
                "jre_bridge_unproved",
                "bridge forward was not presented".to_owned(),
            )
        }
    }

    /// The verdict's own record, when the request selected rule records and the phase can pay for
    /// it: the one owning record of this rule, built after the artifact was committed.
    ///
    /// The verdict states no driver position of its own — it is about the whole body — so a driver
    /// range neither selects nor drops it: a request that selected this category over a range gets
    /// the verdict of the body it asked about.
    pub(crate) fn materialize(
        &self,
        publication: Publication,
        phase: &mut crate::evidence::EvidencePhase,
        budget: &mut jarde_reader::budget::Budget,
    ) -> (Option<BridgeRecord>, crate::evidence::Materialized) {
        let selected = publication.publishes(&[]).then_some(());
        let (records, reached) = phase.materialize(budget, selected, |()| {
            crate::demand_counts::record_built(crate::evidence::RecoveryEvidenceKind::RuleDetails);
            BridgeRecord {
                forwarded: self.forwarded.clone(),
                target: self.target.clone(),
                call_bci: self.call_bci,
                cast_bci: self.cast,
                pure_forward: self.pure_forward,
                erased: self.erased.clone(),
                presented: self.presented,
                refusal: self.refusal.clone(),
            }
        });
        (records.into_iter().next(), reached)
    }
}

/// One verdict as the rule read it, before the plan states it.
struct Verdict {
    forwarded: Option<String>,
    target: Option<CallTarget>,
    call_bci: Option<u32>,
    erased: Option<String>,
    parameter_casts: Vec<BridgeParameterCast>,
    presented: bool,
    pure_forward: bool,
    refusal: Option<BridgeRefusal>,
}

impl Verdict {
    /// The verdict as the plan states it — the refusal, too — whatever was selected.
    fn plan(self, cast: Option<u32>) -> Plan {
        Plan {
            cast,
            parameter_casts: self.parameter_casts,
            presented: self.presented,
            pure_forward: self.pure_forward,
            forwarded: self.forwarded,
            target: self.target,
            call_bci: self.call_bci,
            erased: self.erased,
            refusal: self.refusal,
        }
    }
}

/// The verdict of one member's body, when this rule has one to state.
///
/// `Some` for a member the facts declare a bridge (the rule states whether it presented it), and
/// for a no-flag or non-bridge member whose body is exactly the forward-with-cast shape (the rule
/// states the declaration it is missing). `None` for every other body.
pub(crate) fn plan(facts: &MethodFacts, ssa: &SsaTable, operations: &Operations) -> Option<Plan> {
    let instructions: Vec<&SsaInstruction> = ssa
        .blocks()
        .iter()
        .flat_map(|block| block.instructions())
        .collect();
    let forward = forward_shape(facts, &instructions, operations);
    match (facts.access_flags(), facts.is_bridge()) {
        // No declaration facts: the run cannot tell a bridge from an ordinary member, so it decides
        // nothing — except for a body that *is* the forward-with-cast shape, where the honest answer
        // is the fact the run is missing rather than a presentation on a guess.
        (None, _) => {
            let forward = forward.ok()?;
            // Without the declaration flags, a no-cast forward is not evidence that the class
            // declared this member as a bridge. Preserve the existing undecided behavior.
            let cast_bci = forward.cast_bci?;
            Some(
                Verdict {
                    forwarded: Some(forward.target_spelling()),
                    target: Some(forward.target),
                    call_bci: Some(forward.call_bci),
                    erased: forward.cast_type.clone(),
                    parameter_casts: forward.parameter_casts,
                    presented: false,
                    pure_forward: true,
                    refusal: Some(BridgeRefusal::of(
                        &Refusal::unmet(
                            &BRIDGE,
                            Precondition::Metadata {
                                attribute: "access_flags",
                            },
                            format!(
                                "the body casts the value the invocation at BCI {} returned, and this run states no access flags for the member: whether the class declared it a bridge is not decided",
                                cast_bci
                            ),
                        ),
                        cast_bci,
                    )),
                }
                .plan(None),
            )
        }
        // The class declared this member and did not call it a bridge. Then the body — however much
        // it looks like a forward — keeps its cast quoted, and the run states that the declaration
        // is what kept it.
        (Some(_), false) => {
            let forward = forward.ok()?;
            let cast_bci = forward.cast_bci?;
            Some(
                Verdict {
                    forwarded: Some(forward.target_spelling()),
                    target: Some(forward.target),
                    call_bci: Some(forward.call_bci),
                    erased: forward.cast_type.clone(),
                    parameter_casts: forward.parameter_casts,
                    presented: false,
                    pure_forward: true,
                    refusal: Some(BridgeRefusal::of(
                        &Refusal::shape(
                            "jre_bridge_not_declared",
                            "the class declares this member without the bridge flag, so this rule does not erase its cast: a body that merely looks like a forward is not a bridge".to_string(),
                        ),
                        cast_bci,
                    )),
                }
                .plan(None),
            )
        }
        // A declared bridge: the rule states whether it presented the forward.
        (Some(_), true) => match forward {
            Ok(forward) => Some(
                Verdict {
                    forwarded: Some(forward.target_spelling()),
                    target: Some(forward.target),
                    call_bci: Some(forward.call_bci),
                    erased: forward.cast_type.clone(),
                    parameter_casts: forward.parameter_casts,
                    presented: true,
                    pure_forward: true,
                    refusal: None,
                }
                .plan(forward.cast_bci),
            ),
            Err(refusal) => Some(
                Verdict {
                    forwarded: None,
                    target: None,
                    call_bci: None,
                    erased: None,
                    parameter_casts: Vec::new(),
                    presented: false,
                    pure_forward: false,
                    refusal: Some(BridgeRefusal::of(&refusal, 0)),
                }
                .plan(None),
            ),
        },
    }
}

/// One verified pure forward, with the invocation, its optional return cast and its canonical
/// parameter casts kept separately.
struct Forward {
    target: CallTarget,
    call_bci: u32,
    cast_type: Option<String>,
    cast_bci: Option<u32>,
    parameter_casts: Vec<BridgeParameterCast>,
}

impl Forward {
    fn target_spelling(&self) -> String {
        format!(
            "{}.{}{}",
            source_name(self.target.owner()),
            self.target.name(),
            self.target.descriptor()
        )
    }
}

/// Verifies the forward shape of one body.
///
/// A successful result is every verified pure forward. Its cast is optional; the call identity is
/// retained in either case. `Err` is a shape this rule will not present.
fn forward_shape(
    facts: &MethodFacts,
    instructions: &[&SsaInstruction],
    operations: &Operations,
) -> Result<Forward, Refusal> {
    let descriptor = facts.descriptor();
    let Some((parameters, _)) = parse_method_bytes(&facts.raw_descriptor().0) else {
        return Err(Refusal::shape(
            "jre_bridge_shape",
            format!("the member's own descriptor `{descriptor}` is not one this layer reads"),
        ));
    };
    let is_static = matches!(facts.access_flags(), Some(flags) if flags & ACC_STATIC != 0);
    // The slots the instructions load, in the order the signature declares them: an instance bridge
    // is given its receiver first, and every bridge is given its own parameters in order. A body
    // that loads anything else is not forwarding the call it declares.
    let mut slots: Vec<u16> = Vec::new();
    let mut slot = 0u16;
    if !is_static {
        slots.push(0);
        slot = 1;
    }
    for parameter in &parameters {
        slots.push(slot);
        slot += match parameter {
            Type::Long | Type::Double => 2,
            _ => 1,
        };
    }
    let mut loaded: Vec<ValueId> = Vec::new();
    let mut cursor = 0usize;
    for expected in &slots {
        let Some(instruction) = instructions.get(cursor) else {
            return Err(shape_error(
                "the body ends before it has loaded every parameter",
            ));
        };
        match operations.get(instruction.bci()) {
            Some(Operation::Load { slot }) if slot == expected => {
                if let Some((_, value)) = instruction
                    .writes()
                    .iter()
                    .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
                {
                    loaded.push(*value);
                }
                cursor += 1;
            }
            _ => {
                return Err(shape_error(format!(
                    "the instruction at BCI {} is not the load of the parameter in slot {expected}",
                    instruction.bci()
                )));
            }
        }
    }
    // Between the loads and the invocation, the canonical parameter-cast form checks the
    // parameters it narrows — in parameter order, one cast per parameter, and nothing else. Every
    // cast must read a value one of the bridge's own parameter slots produced; what it *names* is
    // verified against the forwarded invocation's own descriptor right after, because that
    // descriptor is the source method's own signature and the bitwise comparison against it is
    // what makes the cast reconstructible rather than an extra check.
    let mut parameter_casts: Vec<(u16, u32, JvmBytes, ValueId)> = Vec::new();
    loop {
        let Some(next) = instructions.get(cursor) else {
            return Err(shape_error("the body ends before it forwards anything"));
        };
        let Some(Operation::CheckCast { ty }) = operations.get(next.bci()) else {
            break;
        };
        let reads = next
            .reads()
            .iter()
            .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .map(|(_, value)| *value);
        let parameter = loaded[usize::from(!is_static)..]
            .iter()
            .position(|value| Some(*value) == reads);
        let Some(parameter) = parameter else {
            return Err(Refusal::shape(
                "jre_bridge_cast_not_erasure",
                format!(
                    "the cast at BCI {} casts a value that is not one of the bridge's own parameters, so it is a check this rule cannot prove the source re-derives",
                    next.bci()
                ),
            ));
        };
        if let Some(previous) = parameter_casts.last() {
            if parameter as u16 <= previous.0 {
                return Err(Refusal::shape(
                    "jre_bridge_cast_not_erasure",
                    format!(
                        "the cast at BCI {} casts parameter {parameter} out of the parameter order the erased signature declares, so it is not the narrowing a bridge writes before it forwards",
                        next.bci()
                    ),
                ));
            }
        }
        let Some(written) = next
            .writes()
            .iter()
            .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .map(|(_, value)| *value)
        else {
            return Err(shape_error(format!(
                "the cast at BCI {} produces no value this run states",
                next.bci()
            )));
        };
        parameter_casts.push((parameter as u16, next.bci(), ty.clone(), written));
        cursor += 1;
    }
    let Some(invoke) = instructions.get(cursor) else {
        return Err(shape_error("the body ends before it forwards anything"));
    };
    let Some(Operation::Invoke(target)) = operations.get(invoke.bci()) else {
        return Err(shape_error(format!(
            "the instruction at BCI {} is not the invocation a bridge forwards to",
            invoke.bci()
        )));
    };
    // The bitwise criterion, against the one descriptor the source method itself declares: a
    // parameter cast is canonical exactly when it names the type that descriptor takes for the
    // same parameter. Anything else is a check that can fail, which the source re-derives no
    // bridge from.
    if !parameter_casts.is_empty() {
        let Ok(invoked) = descriptor_facts(&target.raw_descriptor().0, DescriptorKind::Method)
        else {
            return Err(shape_error(format!(
                "the forwarded invocation's descriptor `{}` is not one this layer reads",
                target.descriptor()
            )));
        };
        // Preserve the old parse_method_bytes gate over the complete invoked descriptor, not
        // only the parameters that happen to carry casts. Identity comparison below stays raw.
        if !invoked
            .components()
            .all(|component| crate::lambda::type_of_component(component).is_some())
        {
            return Err(shape_error(format!(
                "the forwarded invocation's descriptor `{}` is not one this layer reads",
                target.descriptor()
            )));
        }
        for (parameter, bci, ty, _) in &parameter_casts {
            let canonical = invoked
                .parameters()
                .get(usize::from(*parameter))
                .is_some_and(|parameter| canonical_object_cast(ty, parameter));
            if !canonical {
                let cast_name = ty.to_unicode().unwrap_or_else(|| format!("{:?}", ty.0));
                return Err(Refusal::shape(
                    "jre_bridge_cast_not_erasure",
                    format!(
                        "the cast at BCI {bci} casts parameter {parameter} to `{cast_name}` and the forwarded invocation `{}.{}` does not declare that type for the parameter: a value the erased signature declares as the wider type is not proven to be that narrower one, so that cast is a check that can fail — it is not the narrowing the source re-derives",
                        target.owner(),
                        target.name()
                    ),
                ));
            }
        }
    }
    // The parameters are handed over unchanged: what the invocation reads off the stack is exactly
    // the values the parameter slots produced, in order (its receiver first, when it takes one) —
    // each narrowed parameter read through its own cast instead.
    let operands: Vec<ValueId> = stack_operands(invoke)
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    let receiver = usize::from(!matches!(target.kind(), InvokeKind::Static));
    let Some(receiver_value) = (receiver == 1).then(|| operands.first().copied()).flatten() else {
        return Err(shape_error(
            "the invocation reads no receiver, and the bridge's own signature takes one",
        ));
    };
    if receiver == 1 && !loaded.first().copied().is_some_and(|v| v == receiver_value) {
        return Err(shape_error(
            "the invocation is called on a value that is not the receiver the bridge was given",
        ));
    }
    let given: Vec<ValueId> = operands.iter().skip(receiver).copied().collect();
    let forwarded: Vec<ValueId> = loaded
        .iter()
        .skip(receiver)
        .enumerate()
        .map(|(ordinal, value)| {
            parameter_casts
                .iter()
                .find(|cast| usize::from(cast.0) == ordinal)
                .map_or(*value, |cast| cast.3)
        })
        .collect();
    if given != forwarded {
        return Err(shape_error(
            "the invocation is not given the bridge's own parameters, in order",
        ));
    }
    // The result the invocation produced: what the cast casts and the return returns. A void
    // forward produces none — the canonical specialized-setter bridge is exactly that shape — and
    // then nothing may cast what the invocation never returned.
    let produced: Option<ValueId> = invoke
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value);
    cursor += 1;
    let Some(after) = instructions.get(cursor) else {
        return Err(shape_error(
            "the body ends before it returns the forwarded value",
        ));
    };
    let cast = match (operations.get(after.bci()), produced) {
        (Some(Operation::CheckCast { ty }), Some(produced)) => {
            let reads = after
                .reads()
                .iter()
                .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
                .map(|(_, value)| *value);
            if reads != Some(produced) {
                return Err(Refusal::shape(
                    "jre_bridge_cast_not_erasure",
                    format!(
                        "the cast at BCI {} casts a value that is not the one the forwarded invocation returned, so it is a check this rule cannot prove cannot fail",
                        after.bci()
                    ),
                ));
            }
            // The cast cannot fail, and that is a fact about the **forwarded invocation's own
            // descriptor**: a value the JVM hands back as a `C` is either null or a `C`, so casting
            // it to `C` neither throws nor changes it. What the bridge declares it returns is a
            // different question (it is the *erased* type, which is why the cast exists at all), and
            // it is not evidence about the cast.
            let invocation_returns_the_cast =
                descriptor_facts(&target.raw_descriptor().0, DescriptorKind::Method).is_ok_and(
                    |invoked| {
                        invoked
                            .components()
                            .all(|component| crate::lambda::type_of_component(component).is_some())
                            && invoked
                                .result()
                                .is_some_and(|result| canonical_object_cast(ty, result))
                    },
                );
            if !invocation_returns_the_cast {
                let cast_name = ty.to_unicode().unwrap_or_else(|| format!("{:?}", ty.0));
                return Err(Refusal::shape(
                    "jre_bridge_cast_not_erasure",
                    format!(
                        "the cast at BCI {} casts to `{cast_name}` and the forwarded invocation `{}.{}` does not declare that as its return type, so the cast is not the erasure of the forwarded value: it is a check that can fail",
                        after.bci(),
                        target.owner(),
                        target.name()
                    ),
                ));
            }
            cursor += 1;
            Some((after, ty.clone()))
        }
        (Some(Operation::CheckCast { .. }), None) => {
            return Err(Refusal::shape(
                "jre_bridge_cast_not_erasure",
                format!(
                    "the cast at BCI {} follows a forward that returns nothing, so it checks a value the invocation never produced and this rule cannot prove the source re-derives it",
                    after.bci()
                ),
            ));
        }
        _ => None,
    };
    let Some(returned) = instructions.get(cursor) else {
        return Err(shape_error("the body ends without a return"));
    };
    if operations.get(returned.bci()) != Some(&Operation::Return) {
        return Err(shape_error(format!(
            "the instruction at BCI {} is not the return a bridge ends in",
            returned.bci()
        )));
    }
    if instructions.len() != cursor + 1 {
        return Err(shape_error(format!(
            "the body holds {} instruction(s) beyond the forward, and a bridge does nothing else",
            instructions.len() - cursor - 1
        )));
    }
    // The return returns the forwarded value (or the erased cast of it) and nothing else; a void
    // forward returns nothing, and so must the return.
    let forwarded_value = cast
        .as_ref()
        .and_then(|(instruction, _)| {
            instruction
                .writes()
                .iter()
                .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
                .map(|(_, value)| *value)
        })
        .or(produced);
    let returned_value = returned
        .reads()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value);
    if returned_value != forwarded_value {
        return Err(shape_error(
            "the return does not return the value the forward produced",
        ));
    }
    Ok(Forward {
        target: target.clone(),
        call_bci: invoke.bci(),
        cast_type: cast.as_ref().and_then(|(_, ty)| ty.to_unicode()),
        cast_bci: cast.map(|(instruction, _)| instruction.bci()),
        parameter_casts: parameter_casts
            .into_iter()
            .map(|(parameter, bci, ty, _)| BridgeParameterCast { parameter, bci, ty })
            .collect(),
    })
}

/// The existing object-only bridge cast domain, compared before source spelling. Source
/// expressibility is checked separately by the bridge plan; identity itself never uses display.
pub(crate) fn canonical_object_cast(ty: &JvmBytes, component: &DescriptorComponent) -> bool {
    component.dimensions() == 0 && component.object_name() == Some(ty)
}

/// A shape refusal that names the forward the body failed to be.
fn shape_error(detail: impl std::fmt::Display) -> Refusal {
    Refusal::shape(
        "jre_bridge_shape",
        format!(
            "the body is not the forward a bridge writes: {detail} — a bridge's every instruction is a load of one of its own parameter slots, the single invocation it forwards to, the erasure of that invocation's return value, and the return itself"
        ),
    )
}

/// The Java source spelling of an internal name.
fn source_name(internal: &str) -> String {
    internal.replace('/', ".")
}

/// What one bridge member was presented as, or why it was not (P3 2.2).
///
/// This record is the bridge acceptance's evidence: the member the class declared as a bridge, the
/// invocation it forwarded to (with that invocation's own descriptor), the cast this rule proved to
/// be the erasure, and whether the body was presented. A bridge's presentation is *derived* — the
/// original facts of the artifact are untouched — which is why the record names the forwarded
/// member rather than claiming to have replaced it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BridgeRecord {
    /// The member the body forwards to, as `owner.name(descriptor)`, when a forward was read.
    pub forwarded: Option<String>,
    /// The invocation identity retained from the same `bridge@1` shape proof.
    pub target: Option<CallTarget>,
    /// The invocation BCI within the bridge method, when its target was proven.
    pub call_bci: Option<u32>,
    /// The BCI of the optional redundant return cast owned by `bridge@1`.
    pub cast_bci: Option<u32>,
    /// Whether the bytecode satisfies the pure-forward shape, independent of bridge flags.
    pub pure_forward: bool,
    /// The erased type the bridge casts to, when it casts.
    pub erased: Option<String>,
    /// Whether the body was presented as the forward it is.
    pub presented: bool,
    /// Why it was not, when it was not.
    pub refusal: Option<BridgeRefusal>,
}

/// One bounded, same-run bridge verdict for the class-source assembler.
///
/// This is an adapter handoff, not serialized recovery evidence. Its method identity and flags come
/// from the same request that supplied the bridge plan; its target and verdict come from that plan.
#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceBridgeCandidate {
    /// The physical method this same-run bridge conclusion belongs to, when the entry stated it.
    pub member: Option<jarde_reader::model::PhysicalMethodId>,
    /// The original declaration flags supplied to the bridge rule.
    pub access_flags: Option<u16>,
    /// Whether the same decoded `Code` facts declare exception handlers. Missing code is unknown,
    /// so it conservatively refuses class-source admission.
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

impl BridgeRecord {
    /// Whether this body was presented as the forward its declaration states.
    pub fn presented(&self) -> bool {
        self.presented
    }

    /// The rule this record is answerable to: the one that presented the body or refused it.
    pub fn rule(&self) -> RuleVersion {
        RULE
    }
}

/// Why one bridge body was not presented as a forward.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BridgeRefusal {
    /// The diagnostic code, in the recovery layer's own vocabulary: one `jre_bridge_*` per link of
    /// the shape's verification that can fail.
    pub code: &'static str,
    /// The rule that refused the body.
    pub rule: RuleVersion,
    /// The declared requirement that fell short, when the refusal is one of the rule's own
    /// preconditions rather than a shape that simply is not this one.
    pub requirement: Option<String>,
    /// One sentence stating which link failed.
    pub message: String,
}

impl BridgeRefusal {
    /// The refusal of one body, as the report records it.
    pub(crate) fn of(refusal: &Refusal, at: u32) -> Self {
        Self {
            code: refusal.code(),
            rule: RULE,
            requirement: refusal.requirement().map(Precondition::describe),
            message: format!(
                "the bridge body at BCI {at} was not presented as a forward: {}",
                refusal.message()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use jarde_reader::budget::{Budget, CancellationToken, Limits};

    use crate::facts::{CallTarget, InvokeKind, MethodFacts};

    use super::{BridgeParameterCast, Plan, canonical_object_cast};
    use jarde_reader::classfile::{DescriptorKind, descriptor_facts};
    use jarde_reader::model::JvmBytes;

    #[test]
    fn canonical_cast_and_class_recheck_share_raw_descriptor_identity() {
        let bridge = b"(Ljava/lang/Object;)Ljava/lang/Object;";
        let target = JvmBytes::from_unicode("(Lp/𐐀Value;)Lp/𐐀Value;");
        let descriptor = descriptor_facts(&target.0, DescriptorKind::Method).unwrap();
        let cast = BridgeParameterCast {
            parameter: 0,
            bci: 2,
            ty: JvmBytes::from_unicode("p/𐐀Value"),
        };
        assert!(canonical_object_cast(&cast.ty, &descriptor.parameters()[0]));
        assert!(canonical_object_cast(
            &cast.ty,
            descriptor.result().unwrap()
        ));
        assert!(!crate::source_proof::bridge_parameter_casts_mismatch(
            std::slice::from_ref(&cast),
            bridge,
            &target.0,
        ));
        let misplaced = BridgeParameterCast {
            parameter: 1,
            ..cast.clone()
        };
        assert!(crate::source_proof::bridge_parameter_casts_mismatch(
            &[misplaced],
            bridge,
            &target.0
        ));
        let wrong = BridgeParameterCast {
            ty: JvmBytes::from_unicode("p/Other"),
            ..cast
        };
        assert!(!canonical_object_cast(
            &wrong.ty,
            descriptor.result().unwrap()
        ));
        assert!(crate::source_proof::bridge_parameter_casts_mismatch(
            &[wrong],
            bridge,
            &target.0
        ));

        // Preserve the existing object-only domain; no array or primitive cast is admitted.
        for name in ["[Lp/𐐀Value;", "I"] {
            let field = JvmBytes::from_unicode(name);
            let component = descriptor_facts(&field.0, DescriptorKind::Field).unwrap();
            let raw_cast = JvmBytes::from_unicode(name);
            assert!(!canonical_object_cast(
                &raw_cast,
                component.single().unwrap()
            ));
        }
        // A physical match and a source spelling are separate questions. The plan still refuses
        // these names, while the class recheck's bitwise contract remains a raw comparison.
        let field = JvmBytes::from_unicode("Lp/😀;");
        let component = descriptor_facts(&field.0, DescriptorKind::Field).unwrap();
        assert!(canonical_object_cast(
            &JvmBytes::from_unicode("p/😀"),
            component.single().unwrap()
        ));
        assert!(crate::lambda::type_of_component(component.single().unwrap()).is_none());
        let raw_cast = JvmBytes(vec![b'p', b'/', 0xed, 0xa0, 0x80]);
        let mut field = vec![b'L'];
        field.extend_from_slice(&raw_cast.0);
        field.push(b';');
        let descriptor = descriptor_facts(&field, DescriptorKind::Field).unwrap();
        assert!(canonical_object_cast(
            &raw_cast,
            descriptor.single().unwrap()
        ));
        assert!(crate::lambda::type_of_component(descriptor.single().unwrap()).is_none());
    }

    #[test]
    fn only_a_declared_bridge_is_this_rules_business() {
        // The declaration, not the body, decides: a member the facts do not declare a bridge is
        // never presented through this rule, and one whose facts state nothing at all is not
        // decided at all.
        let ordinary = MethodFacts::new("get", "()Ljava/lang/String;", 1).with_access_flags(0x0001);
        assert!(!ordinary.is_bridge());
        let as_bridge = ordinary.clone().with_access_flags(0x0001 | 0x0040);
        assert!(as_bridge.is_bridge());
        assert_eq!(ordinary.access_flags(), Some(0x0001));
        assert_eq!(MethodFacts::new("get", "()V", 0).access_flags(), None);
        assert!(!MethodFacts::new("get", "()V", 0).is_bridge());
    }

    #[test]
    fn class_source_candidate_obeys_budget_and_cancellation() {
        let plan = Plan {
            cast: None,
            parameter_casts: Vec::new(),
            presented: true,
            pure_forward: true,
            forwarded: Some("Owner.get()Ljava/lang/String;".to_string()),
            target: Some(CallTarget::new(
                InvokeKind::Virtual,
                "Owner",
                "get",
                "()Ljava/lang/String;",
                false,
            )),
            call_bci: Some(1),
            erased: None,
            refusal: None,
        };

        let mut bounded = Budget::new(Limits {
            ir_items: 0,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            plan.class_source_candidate(None, Some(0x1041), false, &mut bounded),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                ..
            })
        ));

        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(Limits::default(), token);
        assert_eq!(
            plan.class_source_candidate(None, Some(0x1041), false, &mut cancelled),
            Err(crate::stop::StopReason::Cancelled { at: Some(1) })
        );
    }
}
