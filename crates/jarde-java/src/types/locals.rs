//! Local variable declaration scope planning, type legalization, and region path ownership.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use jarde_jvm::method_ir::{
    CanonicalBlockId, CanonicalCfg, CanonicalEdgeKind, Definition, PhiInput, RefType, Slot,
    SsaInstruction, SsaTable, Value, ValueId,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{DescriptorKind, MethodCodeFacts, descriptor_facts};
use jarde_reader::error::Error as ReaderError;
use jarde_reader::model::JvmBytes;

use crate::ast::Type;
use crate::decode::Operations;
use crate::facts::{CompareOp, ConstantValue, FieldAccess, InvokeKind, Operation};
use crate::field;
use crate::guard;
use crate::init;
use crate::method_build::*;
use crate::names::{DebugLocal, LocalVariable, NameTable, is_java_identifier};
use crate::region::{CatchClause, FallbackReason, LoopForm, Region};
use crate::reuse;
use crate::stop::{StopReason, charge, poll};

/// The path of a region in the method's region tree (P3 3.1).
///
/// Each step is the index of a nested region inside the one that holds it, so `[2, 1]` is the
/// `else` arm of the third top-level region. The **empty** path is the method body itself, and a
/// declaration written there is in scope for the whole body.
pub(crate) type RegionPath = Vec<u32>;

/// Where each local variable's declaration is written (P3 3.1).
///
/// The invariant this plan keeps: a variable's declaration is written at the start of a region that
/// contains **every** use of that variable — every read and every write — so the declaration is in
/// scope at each of them. A Java local is in scope from its declaration to the end of the block that
/// declares it, and that is not the same thing as "the whole method knows this slot": a slot filled
/// in a `then` arm and read in the `else` arm or after the join is declared in a place where most of
/// its uses cannot see it, and the text does not compile.
///
/// Two cases, and the evidence for each:
///
/// * **the write that first fills the variable is in the innermost region that contains all uses** —
///   then that write's own statement declares the variable with the value it writes, which is the
///   text a source would have (`int x = 1;`) and the text this layer has always written;
/// * **otherwise** the declaration moves to the start of that innermost region and **every** write
///   becomes a plain assignment: the declaration is no longer any write's, so no write may carry it.
///
/// The "innermost region that contains all uses" is read from the region tree itself: every block
/// belongs to exactly one region (the innermost one that claims it), and the region that contains
/// all uses is the longest common prefix of their region paths.
///
/// Which variable a use belongs to is [`crate::reuse`]'s decision, and it is what makes P3 3.4's
/// slot reuse come out right: the two variables one reused slot holds have **disjoint** uses, so
/// each is planned on its own — the arm's own variable is declared at the write that fills it, in
/// the arm, while a variable written in both arms and read after the join is hoisted above the
/// branch. Both rules are the same rule; only the use sets differ.
///
/// A variable whose uses are all inside one **quoted** region is left exactly as it was: a
/// [`Region::Fallback`] writes no Java statements this layer could declare a local in, so there is
/// nothing to hoist into, and that run is already `Mixed`/`Fallback`. The same holds for a use whose
/// block the region tree does not claim: with no region to name, the variable keeps the declaration
/// it has today instead of a guess.
#[derive(Default)]
pub(crate) struct Declarations {
    /// The variables declared at the start of one region, by that region's path, in slot and
    /// variable order.
    pub(crate) at_region: BTreeMap<RegionPath, Vec<HoistedDeclaration>>,
    /// What the plan decided about each variable's type, by that variable's own identity: the one
    /// decision the hoisted declaration, the in-place declaration, the assignments, the conditions
    /// and the returns all present the variable with.
    pub(crate) decided: BTreeMap<LocalVariable, Decided>,
    /// The placement decision for every named, non-parameter local touched by this body. This is
    /// kept beside `at_region`: a missing hoist must say whether the local belongs in its own
    /// lexical region or whether the cross-region evidence was incomplete.
    pub(crate) placements: BTreeMap<LocalVariable, DeclarationPlacement>,
    /// The smallest region that contains a cross-region local whose definition/use proof was
    /// incomplete. An empty path means the method body itself is the only safe refusal boundary.
    pub(crate) incomplete: BTreeMap<RegionPath, String>,
    /// One atomic local declaration/construction projection, keyed by the existing local identity.
    pub(crate) generic_locals: BTreeMap<LocalVariable, GenericLocalProjection>,
    /// Locals whose one direct write from the current receiver and every read are proved to be
    /// receiver positions. The writer may omit only this store and these load values.
    pub(crate) this_aliases: BTreeMap<LocalVariable, ThisAliasProjection>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GenericLocalProjection {
    pub(crate) source_type: String,
    pub(crate) erased: Type,
    pub(crate) type_index: Option<usize>,
    pub(crate) allocation_bci: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ThisAliasProjection {
    pub(crate) store_bci: u32,
    pub(crate) reads: BTreeSet<u32>,
}

/// The lexical declaration decision made before the AST exists.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DeclarationPlacement {
    /// Every access is in one lexical owner; the first write declares the local there.
    Local { owner: RegionPath },
    /// The local is declared at the common owner before its regions and every write is an
    /// assignment. This is used only when all reaching values are backed by writes the builder
    /// will actually present.
    Elevated { owner: RegionPath },
    /// The common lexical owner is known, but an incomplete region or reaching definition prevents
    /// a safe declaration and assignment from being stated.
    Incomplete { owner: RegionPath },
}

/// What the plan decided about one local variable's type before a statement of this body existed.
///
/// Descriptor/producer facts, all physical writes and required uses are reconciled once. The
/// declaration paths, assignments and readers consume that single decision; an unknown relation
/// cannot be replaced by a different guess at a later use.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Decided {
    /// The declared type satisfies this variable's producer, copy and use constraints. Boolean
    /// and char refinements retain their descriptor/constant certificates.
    Type(Type),
    /// No type can be decided for the variable, with the fact that stopped it: a write of it can
    /// then not be published as a declaration, and the structure that write belongs to is refused.
    Unknown(NoType),
}

/// The kind of evidence one int-shaped value carries when considered as a boolean operand.
///
/// A `0`/`1` literal can fill a boolean operand once another operand anchors the expression, but it
/// cannot start a boolean declaration by itself. `Proven` therefore always contains an independent
/// descriptor or already-decided-local fact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BooleanEvidence {
    None,
    Literal,
    Proven,
}

impl BooleanEvidence {
    pub(crate) fn is_boolean(self) -> bool {
        !matches!(self, Self::None)
    }

    pub(crate) fn has_seed(self) -> bool {
        matches!(self, Self::Proven)
    }
}

impl Decided {
    /// Whether this decision states a `boolean`.
    pub(crate) fn is_boolean(&self) -> bool {
        matches!(self, Self::Type(Type::Boolean))
    }
}

/// Why the plan could not decide a variable's type.
///
/// The reasons a declaration cannot state one sound Java type for every write of a local. They
/// are recorded in the plan so the hoisted and in-place paths make the same refusal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NoType {
    /// The value the variable's first write stores has no frame entry that states a type
    /// (`Top`, a category-2 value's second slot, an uninitialized value, a return address).
    NoFrameEntry,
    /// The value the variable's first write stores has a frame entry that names a descriptor this
    /// layer cannot spell as a Java type.
    Unspellable(String),
    ReferenceConstraints {
        relations: Vec<crate::report::ReferenceRelation>,
    },
    /// No single Java declaration was proved sound for the source-local lifetime. This includes
    /// JVM category conflicts and ambiguous or incompatible reference writes.
    ConflictingWrites {
        first: u32,
        later: u32,
        declared: Type,
        observed: Type,
    },
}

impl NoType {
    /// The reason a refused declaration states, at the write that would have carried it.
    pub(crate) fn message(&self, slot: u16, at: u32) -> String {
        match self {
            Self::NoFrameEntry => format!("local {slot} has no frame entry stating its type"),
            Self::Unspellable(name) => format!(
                "the local written at BCI {at} holds a value the frames name `{name}`, which is a descriptor this layer cannot spell as a Java type, so the declaration is refused instead of writing it"
            ),
            Self::ReferenceConstraints { relations } => format!(
                "local {slot} has no unique reference declaration proved compatible with all writes, copies and descriptor uses; relation outcomes for its accesses: {relations:?}; unresolved hierarchy relations do not authorize a conversion"
            ),
            Self::ConflictingWrites {
                first,
                later,
                declared,
                observed,
            } => format!(
                "local {slot} is treated as one source variable, but the selected type `{}` is not proved compatible with the value written at BCI {later} (`{}`); this region is refused instead of publishing a contradictory local (first write at BCI {first})",
                declared.spell(),
                observed.spell()
            ),
        }
    }
}

/// One declaration written at the start of a region instead of at the write that fills the variable.
#[derive(Clone)]
pub(crate) struct HoistedDeclaration {
    pub(crate) variable: LocalVariable,
    /// The plan's own decision ([`Declarations::decided`]) for this variable: the one type both
    /// declaration paths write, so a variable cannot be typed one way above the branch and another
    /// way inside it.
    pub(crate) ty: Type,
    /// The write whose value states the type and whose frame entry states the variable's type: the
    /// anchor the declaration is written under, exactly like the in-place declaration it replaces.
    pub(crate) at: u32,
}

/// What one write's declaration did.
///
/// The three outcomes are three different answers, and the ambiguity this enum removes is the defect
/// the change fixes: before it, `Ok(None)` meant both "no declaration is due" and "the declaration
/// failed and a fallback was written", so a caller could not tell a variable that needs no
/// declaration from one whose declaration was refused — and went on to write the assignment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Declaration {
    /// This write carries the variable's declaration, with the plan's type for it.
    Declared(Type),
    /// No declaration is due: a parameter's (the signature declares it), an already declared
    /// variable's, or a variable with no name to declare.
    NotDue,
    /// No declaration could be written: the plan decided no type for the variable, the fallback that
    /// states why is already recorded, and the assignment this write would otherwise become may not
    /// be written.
    Refused,
}

/// Returns a Java source spelling for a local type only when the current class-source request
/// supplied one unique, complete, non-generic member path for the exact binary type.
///
/// The local's `Type` remains the semantic identity. This helper only projects the declaration
/// token and deliberately refuses ambiguous definitions, top-level `$` names, partial paths, and
/// any generic path whose source arguments this recovery layer does not model.
pub(crate) fn local_declaration_source_type_name(
    ty: &Type,
    targets: &[crate::report::MemberInnerTargetInput],
) -> Option<String> {
    let Type::Reference(name) = ty else {
        return None;
    };
    let binary_name = JvmBytes::from_unicode(&name.replace('.', "/"));
    let mut selected: Option<(jarde_reader::model::PhysicalDefinitionId, String)> = None;
    for target in targets {
        let path = &target.source_type_path;
        if !path.iter().any(|segment| {
            segment.binary_name == binary_name && segment.enclosing_binary_name.is_some()
        }) {
            continue;
        }
        let last = path.last()?;
        if path.len() < 2
            || last.binary_name != target.owner
            || last.definition != target.definition
            || path[path.len() - 2].binary_name != target.outer
            || target.owner.0
                != [
                    target.outer.0.as_slice(),
                    b"$",
                    JvmBytes::from_unicode(&target.simple_name).0.as_slice(),
                ]
                .concat()
            || path.iter().any(|segment| segment.type_parameter_count != 0)
        {
            return None;
        }
        let root = &path[0];
        if root.enclosing_binary_name.is_some()
            || root.binary_name.0.contains(&b'$')
            || crate::names::source_class_name(&root.binary_name).as_deref()
                != Some(root.source_name.as_str())
        {
            return None;
        }
        for pair in path.windows(2) {
            let [outer, member] = pair else {
                unreachable!("a two-element window has two elements")
            };
            let suffix = member
                .source_name
                .strip_prefix(&outer.source_name)
                .and_then(|rest| rest.strip_prefix('.'))?;
            if member.enclosing_binary_name.as_ref() != Some(&outer.binary_name)
                || !is_java_identifier(suffix)
            {
                return None;
            }
        }
        if path[path.len() - 1]
            .source_name
            .strip_prefix(&path[path.len() - 2].source_name)
            .and_then(|rest| rest.strip_prefix('.'))
            != Some(target.simple_name.as_str())
        {
            return None;
        }
        let Some(segment) = path.iter().find(|segment| {
            segment.binary_name == binary_name && segment.enclosing_binary_name.is_some()
        }) else {
            continue;
        };
        let candidate = (segment.definition.clone(), segment.source_name.clone());
        if selected
            .as_ref()
            .is_some_and(|previous| previous != &candidate)
        {
            return None;
        }
        selected = Some(candidate);
    }
    selected.map(|(_, source_name)| source_name)
}

/// Plans where each local variable's declaration is written, and what type every variable's uses
/// are presented with.
///
/// The two are one plan because they are one decision: a variable's type is decided here, by the
/// variable's own identity, before a statement of the body exists, and the declaration's *place*
/// only says where that decision is written. Deciding the type here is what keeps the hoisted path
/// (which runs before any declaration exists) and the in-place path (which used to recognize the
/// declarations it had already written) from answering differently about the same value, and what
/// makes the answer independent of the order the regions are walked in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn declarations(
    regions: &[Region],
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    names: &NameTable,
    reuse: &reuse::Plan,
    parameters: u16,
    has_receiver: bool,
    declaring_class: Option<&str>,
    parameter_types: &BTreeMap<u16, Type>,
    return_type: Option<&Type>,
    fields: &field::Plan,
    debug_locals: &[DebugLocal],
    code: &MethodCodeFacts,
    sites: &init::Sites,
    runtime_release: u16,
    reference_relations: &[crate::report::ReferenceRelationInput],
    declared_types: Option<&crate::report::DeclaredGenericTypes>,
    budget: &mut Budget,
) -> Result<Declarations, StopReason> {
    let mut paths = region_paths(regions);
    populate_structured_finally_instruction_paths(regions, ssa, &mut paths);
    let mut elided_cleanup_bcis = Vec::new();
    for region in regions {
        region.elided_cleanup_bcis(&mut elided_cleanup_bcis);
    }
    let elided_cleanup = elided_cleanup_bcis.into_iter().collect::<BTreeSet<_>>();
    let uses = slot_uses(ssa, operations, reuse, &paths, &elided_cleanup);
    let this_aliases = prove_this_aliases(
        &uses,
        &paths,
        ssa,
        operations,
        reuse,
        names,
        parameters,
        has_receiver,
        declaring_class,
        fields,
        budget,
    )?;
    let short_circuit_booleans = short_circuit_local_booleans(
        regions,
        canonical,
        ssa,
        operations,
        names,
        reuse,
        fields,
        return_type,
        parameters,
        &uses,
        &paths,
        budget,
    )?;
    // The slots declared by resource/catch headers cannot be widened as ordinary body locals.
    let resources = resource_slots(regions);
    let decided = decide_types(
        &uses,
        regions,
        &resources,
        !code.exception_handlers.is_empty(),
        ssa,
        operations,
        reuse,
        parameters,
        has_receiver,
        parameter_types,
        return_type,
        fields,
        &short_circuit_booleans,
        &paths.catch_parameters,
        runtime_release,
        reference_relations,
        budget,
    )?;
    let mut generic_locals = prove_debug_generic_locals(
        debug_locals,
        &uses,
        &decided,
        DebugGenericLocalContext {
            code,
            ssa,
            operations,
            reuse,
            names,
            canonical,
            sites,
        },
        budget,
    )?;
    if let Some(types) = declared_types {
        generic_locals.extend(prove_declared_generic_locals(
            types,
            &uses,
            &decided,
            ssa,
            operations,
            reuse,
            has_receiver,
            budget,
        )?);
    }
    let mut plan = Declarations {
        decided,
        generic_locals,
        this_aliases,
        ..Declarations::default()
    };
    // The slots a guarded statement declares **in its own header** (P3 2.4) were collected before
    // type planning so those same headers are excluded from ordinary body-local proofs.
    // The lexical plan is a plan of the live flow. An uncovered quote is dead only when none of
    // its entry edges can run: an exception edge fed by a real throw site is a live entry even
    // though the normal-flow region walk did not visit its handler. Type decisions above still
    // read every access, including those in a dead quote.
    let mut dead = BTreeSet::new();
    for (index, region) in regions.iter().enumerate() {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        if let Region::Fallback {
            blocks,
            reason: FallbackReason::UncoveredBlocks { .. },
        } = region
            && dead_uncovered_quote(blocks, canonical, budget)?
        {
            dead.insert(child(&[], u32::try_from(index).unwrap_or(u32::MAX)));
        }
    }
    let mut live_uses = BTreeMap::new();
    for (variable, variable_uses) in &uses {
        let at = variable_uses.first().map(|use_| use_.bci);
        poll(budget, at)?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(variable_uses.len()).unwrap_or(u64::MAX),
            at,
        )?;
        let filtered: Vec<SlotUse> = variable_uses
            .iter()
            .filter(|use_| use_.path.as_ref().is_none_or(|path| !dead.contains(path)))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            live_uses.insert(*variable, filtered);
        }
    }
    // The stores and loads that are a monitor statement's own machinery: the slot store whose
    // next instruction is the `monitorenter` it feeds, and the slot load whose next instruction
    // is the `monitorexit` it leaves by. A variable whose every access is one of these is a
    // lock's own temporary — the statement renders its lock expression in the header and its
    // exits beside the body, and no declaration is the text's to write for the slot. A slot the
    // body reuses later keeps its later uses, so the reuse plan's own splitting decides those.
    let mut monitor_machinery: BTreeSet<u32> = BTreeSet::new();
    let mut previous_bci: Option<u32> = None;
    for (bci, operation) in operations.iter() {
        if matches!(operation, Operation::Monitor { .. })
            && let Some(previous) = previous_bci
            && matches!(
                operations.get(previous),
                Some(Operation::Store { .. }) | Some(Operation::Load { .. })
            )
        {
            monitor_machinery.insert(previous);
        }
        previous_bci = Some(*bci);
    }
    for (variable, variable_uses) in &live_uses {
        if plan.this_aliases.contains_key(variable) {
            continue;
        }
        // A parameter's declaration is fixed by the signature. An unproved write cannot be
        // repaired by declaring a different local type, nor may a saved value or a dependent
        // effect survive after that write disappears. Use the existing method-wide declaration
        // closure before building any statements; read-only parameters have no write decision.
        if variable.slot() < parameters {
            if let Some(Type::Reference(declared)) = parameter_types.get(&variable.slot())
                && let Some(Decided::Unknown(reason)) = plan.decided.get(variable)
            {
                poll(budget, variable_uses.first().map(|use_| use_.bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(variable_uses.len()).unwrap_or(u64::MAX),
                    variable_uses.first().map(|use_| use_.bci),
                )?;
                if let Some(write) = variable_uses.iter().find(|use_| use_.written.is_some()) {
                    plan.incomplete.entry(Vec::new()).or_insert_with(|| {
                        format!(
                            "the reference parameter in local {} has fixed type `{declared}`, but its physical writes, including BCI {}, are not proved compatible: {}",
                            variable.slot(),
                            write.bci,
                            reason.message(variable.slot(), write.bci)
                        )
                    });
                }
            }
            continue;
        }
        if names.text(*variable).is_none() {
            continue;
        }
        let Some(owner) = common_owner(variable_uses) else {
            plan.placements.insert(
                *variable,
                DeclarationPlacement::Incomplete { owner: Vec::new() },
            );
            plan.incomplete.entry(Vec::new()).or_insert_with(|| {
                format!(
                    "local {} has an access outside the recovered region tree, so its lexical owner and complete definition-use slice cannot be proved",
                    variable.slot()
                )
            });
            continue;
        };
        let spans_regions = variable_uses
            .iter()
            .any(|use_| use_.path.as_ref() != Some(&owner));
        if !spans_regions {
            plan.placements
                .insert(*variable, DeclarationPlacement::Local { owner });
            continue;
        }
        let has_unpresented_access = variable_uses.iter().any(|use_| {
            use_.path
                .as_ref()
                .is_some_and(|path| paths.fallbacks.contains(path))
        });
        if has_unpresented_access {
            plan.placements.insert(
                *variable,
                DeclarationPlacement::Incomplete {
                    owner: owner.clone(),
                },
            );
            plan.incomplete.entry(owner).or_insert_with(|| {
                format!(
                    "local {} crosses a quoted fallback region; its assignments and consumers cannot be presented as one lexically bound definition-use slice",
                    variable.slot()
                )
            });
            continue;
        }
        // A monitor statement's lock slot — the outer's own, or the nested pair's — whose every
        // access is the statement's machinery: the statement renders its lock expression in the
        // header and its exits beside the body, no text ever reads or writes the slot, and no
        // declaration is the text's to write — exactly as a single `synchronized`'s lock slot
        // never declares one.
        if variable_uses
            .iter()
            .all(|use_| monitor_machinery.contains(&use_.bci))
        {
            continue;
        }
        match prove_disjoint_catch_slot_reuse(
            *variable,
            variable_uses,
            &paths,
            ssa,
            names,
            reuse,
            budget,
        )? {
            DisjointCatchSlotReuse::Disjoint => {
                continue;
            }
            DisjointCatchSlotReuse::Refused { reason } => {
                let owner = common_owner(variable_uses).unwrap_or_default();
                plan.placements.insert(
                    *variable,
                    DeclarationPlacement::Incomplete {
                        owner: owner.clone(),
                    },
                );
                plan.incomplete.entry(owner).or_insert(reason);
                continue;
            }
            DisjointCatchSlotReuse::NotApplicable => {}
        }
        let mut escaping_catch = None;
        for (path, (slot, handler)) in &paths.catch_parameters {
            if *slot == variable.slot()
                && variable_uses.iter().any(|use_| {
                    use_.path
                        .as_ref()
                        .is_some_and(|use_path| use_path.starts_with(path))
                })
                && variable_uses.iter().any(|use_| {
                    !use_
                        .path
                        .as_ref()
                        .is_some_and(|use_path| use_path.starts_with(path))
                })
                && !catch_parameter_stays_in_clause(
                    ssa,
                    operations,
                    variable_uses,
                    path,
                    handler,
                    *slot,
                    budget,
                )?
            {
                escaping_catch = Some(path.clone());
                break;
            }
        }
        if let Some(catch_path) = escaping_catch {
            let owner = common_owner(variable_uses).unwrap_or_default();
            plan.placements.insert(
                *variable,
                DeclarationPlacement::Incomplete {
                    owner: owner.clone(),
                },
            );
            plan.incomplete.entry(owner).or_insert_with(|| {
                format!(
                    "local {} escapes catch parameter scope at region {catch_path:?}; its catch header cannot declare a method-visible local",
                    variable.slot()
                )
            });
            continue;
        }
        if resources.contains(&variable.slot()) {
            continue;
        }
        let Some(region) = declaration_region(variable_uses, &paths) else {
            plan.placements.insert(
                *variable,
                DeclarationPlacement::Incomplete {
                    owner: owner.clone(),
                },
            );
            plan.incomplete.entry(owner).or_insert_with(|| {
                format!(
                    "local {} spans accesses with no complete recovered lexical owner",
                    variable.slot()
                )
            });
            continue;
        };
        // The write that fills the variable first, in method order: the region path a block stands
        // in is the order the regions are written in, and the bytecode index orders the blocks of
        // one region.
        let Some(first) = variable_uses
            .iter()
            .filter(|use_| use_.written.is_some())
            .min_by_key(|use_| (use_.path.clone(), use_.bci))
        else {
            continue;
        };
        if first.path.as_ref() == Some(&owner) {
            // Every use is in the first write's own region: the declaration the write carries is in
            // scope for all of them, which is the text this layer has always written.
            plan.placements
                .insert(*variable, DeclarationPlacement::Local { owner });
            continue;
        }
        let crosses_exception = crosses_exception_region(variable_uses, &paths);
        // The nested cleanup's resources are the same shape: the canonical graph fuses the lead's
        // stores with the protected body, and the certificate proves both cleanup copies read the
        // lead's own values, so the declaration hoists to the statement's lexical parent exactly
        // as the multi-return one does. The write is the lead's and the only one, and every read
        // reaches it through the SSA table — never a fixture's instruction coordinates.
        let nested_cleanup_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                let Region::Guard { plan, .. } = region else {
                    return false;
                };
                matches!(plan.shape(), guard::Shape::NestedCleanupFinally { .. })
                    && plan.lead().0 <= first.bci
                    && first.bci < plan.lead().1
            })
            && variable_uses
                .iter()
                .filter(|use_| use_.written.is_some())
                .count()
                == 1
            && first.written.is_some_and(|written| {
                variable_uses
                    .iter()
                    .filter(|use_| use_.read.is_some())
                    .all(|use_| {
                        use_.read.is_some_and(|read| {
                            resolved_value(read, ssa) == resolved_value(written, ssa)
                        })
                    })
            });
        // The multi-return finally's resource is the same shape once more: the canonical graph
        // fuses the lead's one store with the protected body, and the certificate proves the
        // anchor's condition and all three cleanup copies read that one store's value — so the
        // declaration hoists to the statement's lexical parent exactly as the nullable one does.
        // The slot is the normal cleanup copy's own first load's slot, the lead holds the slot's
        // one definition, and every read the slot has reaches it — the reads the SSA table ties
        // to the one value, never the instruction coordinates of one fixture.
        let multi_return_lead = owner.len() == 1
            && paths.multi_return_guards.contains(&owner)
            && regions.get(owner[0] as usize).is_some_and(|region| {
                let Region::Guard { plan, .. } = region else {
                    return false;
                };
                let guard::Shape::MultiReturnLoopFinally { cleanup, .. } = plan.shape() else {
                    return false;
                };
                let (lead_in, lead_past) = plan.lead();
                if !(lead_in <= first.bci && first.bci < lead_past) {
                    return false;
                }
                if variable_uses
                    .iter()
                    .filter(|use_| use_.written.is_some())
                    .count()
                    != 1
                {
                    return false;
                }
                let Some(Operation::Load { slot }) = operations.get(cleanup[0].0) else {
                    return false;
                };
                if *slot != variable.slot() {
                    return false;
                }
                let Some(written) = first.written else {
                    return false;
                };
                variable_uses
                    .iter()
                    .filter(|use_| use_.read.is_some())
                    .all(|use_| {
                        use_.read.is_some_and(|read| {
                            resolved_value(read, ssa) == resolved_value(written, ssa)
                        })
                    })
            });
        // The nullable resource's lead is the same shape once more: the canonical graph fuses the
        // two-instruction `null` initialisation with the protected body, and the certificate proves
        // both cleanup copies read the resource through their own first load. The slot that load
        // reads is the resource's — read from the instruction, never a fixture's numbering — so the
        // declaration hoists to the statement's lexical parent exactly as the multi-return one does.
        let nullable_resource_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                let Region::Guard { plan, .. } = region else {
                    return false;
                };
                let guard::Shape::NullableResourceFinally { normal_cleanup, .. } = plan.shape()
                else {
                    return false;
                };
                let Some(Operation::Load { slot }) = operations.get(normal_cleanup.0) else {
                    return false;
                };
                *slot == variable.slot() && plan.lead().0 <= first.bci && first.bci < plan.lead().1
            });
        // The fixed void finally's resource is the same shape: one store in the Guard's lead, read
        // by the protected body and by both cleanup copies. Which reads reach that store — and
        // that both closes see the one definition — is the Guard certificate's own SSA proof, so
        // the declaration hoists to the statement's lexical parent exactly as the nullable one does.
        // The proved flag conditional's lead is the same shape: the canonical graph fuses the
        // two-instruction initialisation with the protected body, and the certificate proves
        // both cleanup branches read the one store's value, so the declaration hoists to the
        // statement's lexical parent exactly as the nullable one does.
        let flag_conditional_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                    if matches!(
                        plan.shape(),
                        guard::Shape::FlagConditionalFinally { flag_slot, .. }
                            if *flag_slot == variable.slot()
                    ) && plan.lead().0 <= first.bci && first.bci < plan.lead().1)
            });
        // The proved local-null conditional's lead is the same shape: the canonical graph fuses
        // the two-instruction `null` initialisation with the protected body, and the certificate
        // proves both cleanup branches read the one store's value, so the declaration hoists to
        // the statement's lexical parent exactly as the flag conditional's does.
        let local_null_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                    if matches!(
                        plan.shape(),
                        guard::Shape::LocalNullConditionalFinally { slot, .. }
                            if *slot == variable.slot()
                    ) && plan.lead().0 <= first.bci && first.bci < plan.lead().1)
            });
        // The segmented null-lead's lead is the same two-instruction `null` initialisation: the
        // statement's three copies are the only readers the body's one assignment shares it
        // with, and the certificate's own argument-slot proof says so, so the declaration hoists
        // to the statement's lexical parent exactly as the local-null conditional's does.
        let segmented_null_lead_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                    if matches!(
                        plan.shape(),
                        guard::Shape::SegmentedNullLeadFinally { slot, .. }
                            if *slot == variable.slot()
                    ) && plan.lead().0 <= first.bci && first.bci < plan.lead().1)
            });
        // The segmented null-lead's saved return sits under the statement's conditions, but the
        // early literal's store — the write the certificate hides — is the variable's first, and
        // the normal return reads the slot back after the cleanup: the declaration hoists to the
        // statement's body, the Test5 saved return's own placement.
        let segmented_null_lead_saved = owner.len() == 2
            && owner[1] == 0
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                if matches!(
                    plan.shape(),
                    guard::Shape::SegmentedNullLeadFinally {
                        returns: [(early_save, _), _],
                        ..
                    } if *early_save == first.bci
                ))
            });
        // The proved flag conditional saves the returned value in the body and returns it after
        // the cleanup: the certificate owns the store and the one load that reads it, so the
        // declaration hoists to the statement's lexical parent exactly as the lead does.
        let flag_saved_return = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                if matches!(
                    plan.shape(),
                    guard::Shape::FlagConditionalFinally {
                        saved_return: (save, _),
                        ..
                    } if *save == first.bci
                ))
            });
        // The proved local-null conditional saves the returned value in the body and returns it
        // after the cleanup: the certificate owns the store and the one load that reads it, so
        // the declaration hoists to the statement's lexical parent exactly as the flag
        // conditional's does.
        let local_null_saved_return = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                if matches!(
                    plan.shape(),
                    guard::Shape::LocalNullConditionalFinally {
                        saved_return: (save, _),
                        ..
                    } if *save == first.bci
                ))
            });
        let void_loop_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                    if matches!(plan.shape(), guard::Shape::Finally {
                        completion: guard::FinallyCompletion::Void { .. }, ..
                    }) && plan.lead().0 <= first.bci && first.bci < plan.lead().1)
            });
        // The null-lead straight finally's resource is the same shape again: the two-instruction
        // `aconst_null; astore` initialisation sits in the Guard's lead, the body assigns the
        // same slot, and both cleanup copies' one call reads it — the certificate's own
        // argument-slot proof. The lead this shape carries is one statement, and a local store
        // inside it is always that initialisation (the field-assignment lead writes a field, not
        // a local), so the declaration hoists to the statement's lexical parent exactly as the
        // void loop's does.
        let null_lead_straight = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                    if matches!(plan.shape(), guard::Shape::Finally {
                        completion: guard::FinallyCompletion::SavedReturn { .. }, ..
                    }) && plan.lead().0 <= first.bci && first.bci < plan.lead().1)
            });
        // The resource guard's lead is the same shape once more, with the statement's own
        // construction in it: the resource local's one store and the locals the chain fills stand
        // there, their reads run inside the protected body and after the statement, and the
        // certificate proves the resource local's reads reach that one store — so the declarations
        // hoist to the statement's lexical parent exactly as the void loop's does. A placement that
        // does not cover every use is still reverted by the validation below.
        let resource_guard_lead = owner.len() == 1
            && regions.get(owner[0] as usize).is_some_and(|region| {
                matches!(region, Region::Guard { plan, .. }
                    if matches!(plan.shape(), guard::Shape::ResourceGuardFinally { .. })
                        && plan.lead().0 <= first.bci && first.bci < plan.lead().1)
            });
        let has_increment = variable_uses.iter().any(|use_| {
            use_.written.is_some()
                && matches!(operations.get(use_.bci), Some(Operation::Increment { .. }))
        });
        let store_type_is_proven =
            cross_exception_store_type_is_proven(plan.decided.get(variable), has_increment);
        // The shared finally's joined value is certified by its own completion: the certificate's
        // two saves are this variable's only writes and the join's one read is its only read, so
        // the variable is the slot those saves store — the joined value's slot — by the SSA table's
        // own attribution, and no slot number of its own is consulted.
        let joined_value_certified = matches!(
            plan.decided.get(variable),
            Some(Decided::Type(Type::Boolean))
        ) && regions.iter().any(|region| {
            let Region::Guard { plan, .. } = region else {
                return false;
            };
            let guard::Shape::SharedFinally {
                completion: guard::SharedFinallyCompletion::JoinedValue { saves, .. },
                ..
            } = plan.shape()
            else {
                return false;
            };
            plan.join().is_some_and(|join| {
                variable_uses
                    .iter()
                    .filter(|use_| use_.written.is_some())
                    .map(|use_| use_.bci)
                    .collect::<BTreeSet<_>>()
                    == saves.iter().copied().collect()
                    && variable_uses
                        .iter()
                        .filter(|use_| use_.read.is_some())
                        .map(|use_| use_.bci)
                        .collect::<BTreeSet<_>>()
                        == [join.bci()].into_iter().collect()
            })
        });
        if crosses_exception
            && !nested_cleanup_lead
            && !multi_return_lead
            && !nullable_resource_lead
            && !flag_conditional_lead
            && !local_null_lead
            && !segmented_null_lead_lead
            && !segmented_null_lead_saved
            && !flag_saved_return
            && !local_null_saved_return
            && !void_loop_lead
            && !null_lead_straight
            && !resource_guard_lead
            && (!store_type_is_proven
                || !(joined_value_certified
                    || all_reads_reach_source_writes(
                        ssa,
                        operations,
                        variable_uses,
                        &paths,
                        &elided_cleanup,
                        budget,
                    )?))
        {
            plan.placements.insert(
                *variable,
                DeclarationPlacement::Incomplete {
                    owner: region.clone(),
                },
            );
            plan.incomplete.entry(region).or_insert_with(|| {
                format!(
                    "local {} crosses a protected region, but SSA does not prove that every path to its reads reaches a presented write",
                    variable.slot()
                )
            });
            continue;
        }
        // The declaration states the type the plan decided for this variable — the same answer the
        // write that fills it would state in place. A variable whose type could not be decided keeps
        // the write's own refusal, which is what the in-place path states for it.
        let Some(Decided::Type(ty)) = plan.decided.get(variable) else {
            continue;
        };
        plan.placements.insert(
            *variable,
            DeclarationPlacement::Elevated {
                owner: region.clone(),
            },
        );
        plan.at_region
            .entry(region)
            .or_default()
            .push(HoistedDeclaration {
                variable: *variable,
                ty: ty.clone(),
                at: first.bci,
            });
    }
    let invalid = validate_declaration_placements(&plan, &live_uses, budget)?;
    for (variable, owner) in invalid {
        for declarations in plan.at_region.values_mut() {
            declarations.retain(|declaration| declaration.variable != variable);
        }
        plan.placements.insert(
            variable,
            DeclarationPlacement::Incomplete {
                owner: owner.clone(),
            },
        );
        plan.incomplete.entry(owner).or_insert_with(|| {
            format!(
                "local {} has a declaration placement that does not cover all known reads and writes",
                variable.slot()
            )
        });
    }
    plan.generic_locals.retain(|variable, _| {
        matches!(
            plan.placements.get(variable),
            Some(DeclarationPlacement::Local { .. })
        )
    });
    Ok(plan)
}

/// Prove the one local alias this change removes: one non-parameter local is written directly
/// from the method receiver, and every load of that exact local value is the receiver of an
/// ordinary call/instance-field access or the sole argument to Objects.isNull.
///
/// The proof uses the existing local identity and SSA use graph. It deliberately does not follow
/// copies, phi inputs, or values through arbitrary expressions. Any access outside a presented
/// region, any unsupported consumer, or any extra SSA use simply leaves the old local projection
/// in place.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_this_aliases(
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    paths: &RegionPaths,
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    names: &NameTable,
    parameters: u16,
    has_receiver: bool,
    declaring_class: Option<&str>,
    fields: &field::Plan,
    budget: &mut Budget,
) -> Result<BTreeMap<LocalVariable, ThisAliasProjection>, StopReason> {
    let mut aliases = BTreeMap::new();
    if !has_receiver {
        return Ok(aliases);
    }
    let mut paths_by_bci: Option<BTreeMap<u32, Option<RegionPath>>> = None;
    let mut trivial_alias_phis: Option<BTreeSet<(CanonicalBlockId, u16, ValueId)>> = None;
    for (variable, accesses) in uses {
        let first_bci = accesses.first().map(|access| access.bci);
        poll(budget, first_bci)?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(accesses.len()).unwrap_or(u64::MAX),
            first_bci,
        )?;
        if variable.slot() < parameters || variable.slot() == 0 || names.text(*variable).is_none() {
            continue;
        }
        if accesses.iter().any(|access| {
            access
                .path
                .as_ref()
                .is_none_or(|path| paths.fallbacks.contains(path))
        }) {
            continue;
        }
        let writes = accesses
            .iter()
            .filter(|access| access.written.is_some())
            .collect::<Vec<_>>();
        let reads = accesses
            .iter()
            .filter(|access| access.read.is_some())
            .collect::<Vec<_>>();
        let [write] = writes.as_slice() else {
            continue;
        };
        let Some(written) = write.written else {
            continue;
        };
        let Some(stored) = write.stored else {
            continue;
        };
        let Some(Operation::Store { slot }) = operations.get(write.bci) else {
            continue;
        };
        if *slot != variable.slot() || reads.is_empty() {
            continue;
        }
        let Some(store_instruction) = instruction_at(ssa, write.bci) else {
            continue;
        };
        if store_instruction.reads() != [(Slot::Stack(0), stored)]
            || store_instruction.writes() != [(Slot::Local(variable.slot()), written)]
            || !matches!(
                ssa.value(written).def(),
                Definition::Instruction { bci, .. } if *bci == write.bci
            )
        {
            continue;
        }
        let Definition::Instruction {
            bci: receiver_load, ..
        } = ssa.value(stored).def()
        else {
            continue;
        };
        let receiver_load = *receiver_load;
        let Some(Operation::Load { slot: 0 }) = operations.get(receiver_load) else {
            continue;
        };
        let Some(receiver_instruction) = instruction_at(ssa, receiver_load) else {
            continue;
        };
        let [(Slot::Local(0), receiver_value)] = receiver_instruction.reads() else {
            continue;
        };
        if !matches!(
            ssa.value(*receiver_value).def(),
            Definition::Entry {
                slot: Slot::Local(0),
                ..
            }
        ) {
            continue;
        }
        let [(Slot::Stack(_), loaded_receiver)] = receiver_instruction.writes() else {
            continue;
        };
        if *loaded_receiver != stored || ssa.value(written).replaced_by().is_some() {
            continue;
        }
        let expected_reads = reads
            .iter()
            .map(|access| access.bci)
            .collect::<BTreeSet<_>>();
        let direct_reads = ssa
            .value(written)
            .uses()
            .iter()
            .filter_map(|use_| use_.bci())
            .collect::<BTreeSet<_>>();
        let direct_use_count = ssa
            .value(written)
            .uses()
            .iter()
            .filter(|use_| use_.bci().is_some())
            .count();
        let phi_uses = ssa
            .value(written)
            .uses()
            .iter()
            .filter(|use_| use_.bci().is_none())
            .collect::<Vec<_>>();
        if !phi_uses.is_empty() && trivial_alias_phis.is_none() {
            let mut proven = BTreeSet::new();
            for (_, value) in ssa.values_with_ids() {
                poll(budget, first_bci)?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, first_bci)?;
                if let (
                    Definition::Phi {
                        block,
                        slot: Slot::Local(slot),
                    },
                    Some(replaced_by),
                ) = (value.def(), value.replaced_by())
                {
                    proven.insert((block.clone(), *slot, replaced_by));
                }
            }
            trivial_alias_phis = Some(proven);
        }
        let trivial_phis = phi_uses.iter().all(|use_| {
            trivial_alias_phis.as_ref().is_some_and(|proven| {
                proven.contains(&(use_.block().clone(), variable.slot(), written))
            })
        });
        if direct_reads != expected_reads
            || expected_reads.len() != reads.len()
            || direct_use_count != reads.len()
            || !trivial_phis
        {
            continue;
        }
        let mut complete = true;
        for access in &reads {
            poll(budget, Some(access.bci))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(access.bci),
            )?;
            let Some(read_value) = access.read else {
                complete = false;
                break;
            };
            if read_value != written
                || reuse.variable_at(variable.slot(), access.bci) != Some(*variable)
            {
                complete = false;
                break;
            }
            let Some(Operation::Load { slot: read_slot }) = operations.get(access.bci) else {
                complete = false;
                break;
            };
            if *read_slot != variable.slot() {
                complete = false;
                break;
            }
            let Some(load) = instruction_at(ssa, access.bci) else {
                complete = false;
                break;
            };
            let Some(source) = load.reads().iter().find_map(|(slot, value)| {
                (*slot == Slot::Local(variable.slot())).then_some(*value)
            }) else {
                complete = false;
                break;
            };
            let Some(loaded) = load
                .writes()
                .iter()
                .find_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
            else {
                complete = false;
                break;
            };
            if !matches!(load.reads(), [(Slot::Local(_), _)])
                || !matches!(load.writes(), [(Slot::Stack(_), _)])
                || source != written
            {
                complete = false;
                break;
            }
            let [consumer] = ssa.value(loaded).uses() else {
                complete = false;
                break;
            };
            let Some(consumer_bci) = consumer.bci() else {
                complete = false;
                break;
            };
            let Some(consumer_instruction) = instruction_at(ssa, consumer_bci) else {
                complete = false;
                break;
            };
            if paths_by_bci.is_none() {
                let mut indexed = BTreeMap::new();
                for block in ssa.blocks() {
                    let path = paths.paths.get(block.block()).cloned();
                    for instruction in block.instructions() {
                        poll(budget, Some(instruction.bci()))?;
                        charge(
                            budget,
                            CountedBudgetDimension::AnalysisSteps,
                            1,
                            Some(instruction.bci()),
                        )?;
                        indexed.insert(instruction.bci(), path.clone());
                    }
                }
                paths_by_bci = Some(indexed);
            }
            let Some(paths_by_bci) = paths_by_bci.as_ref() else {
                unreachable!("the BCI paths were indexed above")
            };
            if !bci_is_in_presented_region(paths_by_bci, paths, write.bci)
                || !bci_is_in_presented_region(paths_by_bci, paths, receiver_load)
                || !bci_is_in_presented_region(paths_by_bci, paths, consumer_bci)
            {
                complete = false;
                break;
            }
            if !supported_this_alias_consumer(
                operations.get(consumer_bci),
                consumer_instruction,
                loaded,
                declaring_class,
                fields,
            ) {
                complete = false;
                break;
            }
        }
        if complete {
            aliases.insert(
                *variable,
                ThisAliasProjection {
                    store_bci: write.bci,
                    reads: expected_reads,
                },
            );
        }
    }
    Ok(aliases)
}

pub(crate) fn supported_this_alias_consumer(
    operation: Option<&Operation>,
    instruction: &SsaInstruction,
    loaded: ValueId,
    declaring_class: Option<&str>,
    fields: &field::Plan,
) -> bool {
    let operands = stack_operands(instruction);
    match operation {
        Some(Operation::Invoke(target))
            if matches!(target.kind(), InvokeKind::Virtual | InvokeKind::Interface)
                || (target.kind() == InvokeKind::Special
                    && declaring_class == Some(target.owner())) =>
        {
            let Ok(descriptor) =
                descriptor_facts(target.raw_descriptor().0.as_slice(), DescriptorKind::Method)
            else {
                return false;
            };
            let Some(_) = descriptor.parameter_slots() else {
                return false;
            };
            operands
                .iter()
                .any(|(slot, value)| *slot == Slot::Stack(0) && *value == loaded)
        }
        Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Static
                && target.owner() == "java/util/Objects"
                && target.name() == "isNull"
                && target.descriptor() == "(Ljava/lang/Object;)Z" =>
        {
            operands.as_slice() == [(Slot::Stack(0), loaded)]
        }
        Some(Operation::Field {
            access: FieldAccess::Read,
            is_static: false,
            ..
        }) => {
            fields.claim(instruction.bci()).is_some()
                && operands.as_slice() == [(Slot::Stack(0), loaded)]
        }
        Some(Operation::Field {
            access: FieldAccess::Write,
            is_static: false,
            ..
        }) => {
            fields.claim(instruction.bci()).is_some()
                && operands
                    .iter()
                    .any(|(slot, value)| *slot == Slot::Stack(0) && *value == loaded)
        }
        _ => false,
    }
}

pub(crate) fn bci_is_in_presented_region(
    paths_by_bci: &BTreeMap<u32, Option<RegionPath>>,
    paths: &RegionPaths,
    bci: u32,
) -> bool {
    paths_by_bci
        .get(&bci)
        .and_then(Option::as_ref)
        .is_some_and(|path| !paths.fallbacks.contains(path))
}

/// Choose a declared source application in the same local identity/placement plan as erasure.
/// Every write must fit, and each source-sensitive consumer must carry its selected member facts.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_declared_generic_locals(
    types: &crate::report::DeclaredGenericTypes,
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    decided: &BTreeMap<LocalVariable, Decided>,
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    has_receiver: bool,
    budget: &mut Budget,
) -> Result<BTreeMap<LocalVariable, GenericLocalProjection>, StopReason> {
    use crate::generic_types::{
        erased_type, has_source_arguments, proved_assignment, spell_declared_type,
    };
    use crate::report::DeclaredGenericMemberTypes;
    let mut projections = BTreeMap::new();
    if types.values.len() != ssa.values().len() {
        return Ok(projections);
    }
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        ssa.values().len() as u64,
        None,
    )?;
    let indices: BTreeMap<_, _> = ssa
        .values_with_ids()
        .enumerate()
        .map(|(index, (id, _))| (id, index))
        .collect();
    let bounds = crate::assignability::reference_bounds(ssa, operations, has_receiver, budget)
        .map_err(|error| crate::stop::stop_from_error(budget, error, None))?;
    let mut requirements = BTreeMap::<LocalVariable, Vec<(u8, Option<usize>)>>::new();
    let mut add_requirement = |value, required, budget: &mut Budget| -> Result<(), StopReason> {
        for (slot, bci, peel) in bounds
            .local_sources(value, budget)
            .map_err(|error| crate::stop::stop_from_error(budget, error, None))?
        {
            if let Some(variable) = reuse.variable_at(slot, bci) {
                charge(budget, CountedBudgetDimension::IrItems, 1, Some(bci))?;
                requirements
                    .entry(variable)
                    .or_default()
                    .push((peel, required));
            }
        }
        Ok(())
    };
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            let bci = instruction.bci();
            poll(budget, Some(bci))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                instruction.reads().len() as u64,
                Some(bci),
            )?;
            let stack: Vec<_> = instruction
                .reads()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Stack(depth) => Some((*depth, *value)),
                    _ => None,
                })
                .collect();
            let mut member = None;
            for (owner, candidate) in &types.members {
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                let at = match candidate {
                    DeclaredGenericMemberTypes::Field { bci, .. }
                    | DeclaredGenericMemberTypes::Method { bci, .. } => *bci,
                };
                if owner == block.block() && at == bci {
                    member = Some(candidate);
                    break;
                }
            }
            match operations.get(bci) {
                Some(Operation::Invoke(target)) => {
                    let mut stack = stack;
                    stack.sort_unstable_by_key(|(depth, _)| *depth);
                    let formal = match member {
                        Some(DeclaredGenericMemberTypes::Method {
                            application,
                            parameters,
                            result,
                            ..
                        }) => {
                            let descriptor = jarde_reader::classfile::descriptor_facts(
                                &target.raw_descriptor().0,
                                jarde_reader::classfile::DescriptorKind::Method,
                            )
                            .ok();
                            let mut compatible = descriptor.as_ref().is_some_and(|descriptor| {
                                descriptor.parameters().len() == parameters.len()
                            });
                            let mut unique = false;
                            for call in &types.unique_calls {
                                charge(
                                    budget,
                                    CountedBudgetDimension::AnalysisSteps,
                                    1,
                                    Some(bci),
                                )?;
                                if call.bci == bci && &call.block == block.block() {
                                    unique = true;
                                    break;
                                }
                            }
                            compatible &= unique;
                            if let Some(descriptor) = &descriptor {
                                let receiver = usize::from(target.kind() != InvokeKind::Static);
                                for (position, (parameter, original)) in
                                    parameters.iter().zip(descriptor.parameters()).enumerate()
                                {
                                    let actual = erased_type(types, *parameter, budget).map_err(
                                        |error| {
                                            crate::stop::stop_from_error(budget, error, Some(bci))
                                        },
                                    )?;
                                    if actual != crate::lambda::type_of_component(original) {
                                        let index = stack
                                            .get(receiver + position)
                                            .and_then(|(_, value)| indices.get(value));
                                        compatible &=
                                            if let Some(index) = index {
                                                crate::generic_types::proved_declared_conversion(
                                                    types, *index, *parameter, budget,
                                                )
                                                .map_err(|error| {
                                                    crate::stop::stop_from_error(
                                                        budget,
                                                        error,
                                                        Some(bci),
                                                    )
                                                })?
                                            } else {
                                                false
                                            };
                                    }
                                }
                                if let Some(result) = result {
                                    let actual =
                                        erased_type(types, *result, budget).map_err(|error| {
                                            crate::stop::stop_from_error(budget, error, Some(bci))
                                        })?;
                                    let original = descriptor
                                        .result()
                                        .and_then(crate::lambda::type_of_component);
                                    if actual != original
                                        || has_source_arguments(types, *result, budget).map_err(
                                            |error| {
                                                crate::stop::stop_from_error(
                                                    budget,
                                                    error,
                                                    Some(bci),
                                                )
                                            },
                                        )?
                                    {
                                        compatible &= generic_result_consumers_have_physical_cast(
                                            ssa,
                                            operations,
                                            instruction,
                                            actual.as_ref(),
                                            budget,
                                        )?;
                                    }
                                }
                            }
                            if compatible {
                                Some((*application, parameters))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    let receiver = usize::from(target.kind() != InvokeKind::Static);
                    if receiver == 1
                        && let Some((_, value)) = stack.first()
                    {
                        add_requirement(
                            *value,
                            formal.as_ref().map(|(application, _)| *application),
                            budget,
                        )?;
                    }
                    for (position, (_, value)) in stack.iter().skip(receiver).enumerate() {
                        let required = formal
                            .as_ref()
                            .and_then(|(_, parameters)| parameters.get(position))
                            .copied();
                        add_requirement(*value, required, budget)?;
                    }
                }
                Some(Operation::Field {
                    access,
                    is_static,
                    descriptor,
                    ..
                }) => {
                    let mut stack = stack;
                    stack.sort_unstable_by_key(|(depth, _)| *depth);
                    if !is_static && let Some((_, receiver)) = stack.first() {
                        let application = match member {
                            Some(DeclaredGenericMemberTypes::Field {
                                application, ty, ..
                            }) => {
                                let actual = erased_type(types, *ty, budget).map_err(|error| {
                                    crate::stop::stop_from_error(budget, error, Some(bci))
                                })?;
                                let original = jarde_reader::classfile::descriptor_facts(
                                    &descriptor.0,
                                    jarde_reader::classfile::DescriptorKind::Field,
                                )
                                .ok()
                                .and_then(|facts| {
                                    facts.single().and_then(crate::lambda::type_of_component)
                                });
                                let changed = actual != original
                                    || has_source_arguments(types, *ty, budget).map_err(
                                        |error| {
                                            crate::stop::stop_from_error(budget, error, Some(bci))
                                        },
                                    )?;
                                let closed = !changed
                                    || (*access == FieldAccess::Read
                                        && generic_result_consumers_have_physical_cast(
                                            ssa,
                                            operations,
                                            instruction,
                                            actual.as_ref(),
                                            budget,
                                        )?);
                                closed.then_some(*application)
                            }
                            _ => None,
                        };
                        add_requirement(*receiver, application, budget)?;
                    }
                    if *access == FieldAccess::Write
                        && let Some((_, value)) = stack.last()
                    {
                        let required = match member {
                            Some(DeclaredGenericMemberTypes::Field { ty, .. }) => Some(*ty),
                            _ => None,
                        };
                        add_requirement(*value, required, budget)?;
                    }
                }
                Some(Operation::Return) => {
                    for (_, value) in stack {
                        add_requirement(value, types.result, budget)?;
                    }
                }
                Some(Operation::Comparison { .. } | Operation::InstanceOf { .. }) => {
                    // Generic arguments participate in reference comparability even when their
                    // erasures are equal. Keep the original declaration until the final-source
                    // comparison proof can check both operands together.
                    for (_, value) in stack {
                        add_requirement(value, None, budget)?;
                    }
                }
                // Other reference positions retain exactly the same erasure. The ordinary
                // declaration/scope/effect proofs continue to own these operations.
                _ => {}
            }
        }
    }
    for (variable, accesses) in uses {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        let Some(Decided::Type(erased @ Type::Reference(_))) = decided.get(variable) else {
            continue;
        };
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            accesses.len() as u64,
            None,
        )?;
        let writes: Vec<_> = accesses
            .iter()
            .filter_map(|access| access.stored.or(access.written))
            .collect();
        if writes.is_empty() {
            continue;
        }
        let mut incoming = Vec::new();
        let mut complete = true;
        for value in writes {
            let Some(Some(nodes)) = indices
                .get(&value)
                .and_then(|index| types.values.get(*index))
            else {
                complete = false;
                break;
            };
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                nodes.len() as u64,
                None,
            )?;
            incoming.extend(nodes.iter().copied());
        }
        if !complete || incoming.is_empty() {
            continue;
        }
        for candidate in &types.admissible {
            poll(budget, None)?;
            let candidate_erasure = erased_type(types, *candidate, budget)
                .map_err(|error| crate::stop::stop_from_error(budget, error, None))?;
            if candidate_erasure.as_ref() != Some(erased)
                || !has_source_arguments(types, *candidate, budget)
                    .map_err(|error| crate::stop::stop_from_error(budget, error, None))?
            {
                continue;
            }
            let mut valid = true;
            for source in &incoming {
                if !proved_assignment(types, *source, *candidate, budget)
                    .map_err(|error| crate::stop::stop_from_error(budget, error, None))?
                {
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            for (peel, required) in requirements.get(variable).into_iter().flatten() {
                let Some(required) = required else {
                    valid = false;
                    break;
                };
                let mut source = *candidate;
                for _ in 0..*peel {
                    let Some(crate::report::DeclaredGenericType::Array(component)) =
                        types.types.get(source)
                    else {
                        valid = false;
                        break;
                    };
                    source = *component;
                }
                if !valid
                    || !proved_assignment(types, source, *required, budget)
                        .map_err(|error| crate::stop::stop_from_error(budget, error, None))?
                {
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            let Some(source_type) = spell_declared_type(types, *candidate, budget)
                .map_err(|error| crate::stop::stop_from_error(budget, error, None))?
            else {
                continue;
            };
            charge(budget, CountedBudgetDimension::IrItems, 1, None)?;
            projections.insert(
                *variable,
                GenericLocalProjection {
                    source_type,
                    erased: erased.clone(),
                    type_index: Some(*candidate),
                    allocation_bci: None,
                },
            );
            break;
        }
    }
    Ok(projections)
}

/// A more precise member result must meet an original physical type check before a consumer
/// can rely on the new source type. In particular a field's old Object result must not silently
/// retarget an overload, and a nested parameterized receiver must not acquire changed formals.
/// Copy identities come from SSA; no stack-opcode or textual-expression reconstruction is used.
pub(crate) fn generic_result_consumers_have_physical_cast(
    ssa: &SsaTable,
    operations: &Operations,
    producer: &SsaInstruction,
    required: Option<&Type>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(required) = required else {
        return Ok(false);
    };
    let mut pending = Vec::new();
    let mut seen = BTreeSet::new();
    for (slot, value) in producer.writes() {
        if matches!(slot, Slot::Stack(_)) {
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                1,
                Some(producer.bci()),
            )?;
            pending.push(*value);
        }
    }
    while let Some(value) = pending.pop() {
        poll(budget, Some(producer.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(producer.bci()),
        )?;
        if !seen.insert(value) {
            continue;
        }
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(producer.bci()),
        )?;
        for consumer in ssa.value(value).uses() {
            let Some(bci) = consumer.bci() else {
                return Ok(false);
            };
            let mut instruction = None;
            for block in ssa.blocks() {
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                if block.block() != consumer.block() {
                    continue;
                }
                for candidate in block.instructions() {
                    charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                    if candidate.bci() == bci {
                        instruction = Some(candidate);
                        break;
                    }
                }
                break;
            }
            let Some(instruction) = instruction else {
                return Ok(false);
            };
            let mut copied = false;
            for (output, input) in instruction.copies() {
                if *input == value {
                    charge(budget, CountedBudgetDimension::IrItems, 1, Some(bci))?;
                    pending.push(*output);
                    copied = true;
                }
            }
            if copied {
                continue;
            }
            match operations.get(bci) {
                Some(Operation::CheckCast { ty })
                    if spell_class_operand(ty).as_deref() == Some(required.spell()) => {}
                _ => return Ok(false),
            }
        }
    }
    Ok(true)
}

#[derive(Clone, Copy)]
pub(crate) struct DebugGenericLocalContext<'a> {
    pub(crate) code: &'a MethodCodeFacts,
    pub(crate) ssa: &'a SsaTable,
    pub(crate) operations: &'a Operations,
    pub(crate) reuse: &'a reuse::Plan,
    pub(crate) names: &'a NameTable,
    pub(crate) canonical: &'a CanonicalCfg,
    pub(crate) sites: &'a init::Sites,
}

/// Proves the existing LVTT allocation projection before declaration and allocation AST emission.
/// It remains until the declared-type path covers its valid source/diamond contract together.
pub(crate) fn prove_debug_generic_locals(
    debug_locals: &[DebugLocal],
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    decided: &BTreeMap<LocalVariable, Decided>,
    ctx: DebugGenericLocalContext<'_>,
    budget: &mut Budget,
) -> Result<BTreeMap<LocalVariable, GenericLocalProjection>, StopReason> {
    let DebugGenericLocalContext {
        code,
        ssa,
        operations,
        reuse,
        names,
        canonical,
        sites,
    } = ctx;
    let mut projections = BTreeMap::new();
    if code.stopped_at.is_some()
        || !code.exception_handlers.is_empty()
        || canonical.blocks().len() != 1
        || ssa.blocks().len() != 1
        || !ssa.phis().is_empty()
    {
        return Ok(projections);
    }
    for local in debug_locals {
        let Some(signature) = local.generic_signature() else {
            continue;
        };
        let Some(descriptor) = local.descriptor() else {
            continue;
        };
        let Some((start, end)) = local.range() else {
            continue;
        };
        poll(budget, Some(start))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(start))?;
        if descriptor != b"Ljava/util/Map;"
            || debug_locals
                .iter()
                .filter(|record| record.slot() == local.slot())
                .count()
                != 1
        {
            continue;
        }
        let parsed = match jarde_reader::signature::parse_field_signature(signature, budget) {
            Ok(signature) => signature,
            Err(error) => match signature_parse_stop(error, start) {
                Some(stop) => return Err(stop),
                None => continue,
            },
        };
        if !is_map_of_strings(&parsed.ty) {
            continue;
        }
        let Some(variable) = reuse.variable_at(local.slot(), start) else {
            continue;
        };
        if names
            .name(variable)
            .and_then(crate::names::RenderedName::raw)
            != Some(local.name())
            || !matches!(
                decided.get(&variable),
                Some(Decided::Type(Type::Reference(name))) if name == "java.util.HashMap"
            )
        {
            continue;
        }
        let Some(variable_uses) = uses.get(&variable) else {
            continue;
        };
        let mut writes = variable_uses.iter().filter(|use_| use_.written.is_some());
        let Some(write) = writes.next() else {
            continue;
        };
        if writes.next().is_some()
            || variable_uses
                .iter()
                .filter(|use_| use_.read.is_some())
                .count()
                != 1
            || variable_uses.iter().any(|use_| {
                (use_.bci < start && (use_.written.is_none() || use_.bci != write.bci))
                    || use_.bci >= end
            })
        {
            continue;
        }
        let Some(stored) = write.stored else {
            continue;
        };
        let Some(store) = code.instructions.iter().find(|fact| fact.bci == write.bci) else {
            continue;
        };
        if write.bci.checked_add(store.width) != Some(start)
            || !matches!(operations.get(write.bci), Some(Operation::Store { slot }) if *slot == variable.slot())
        {
            continue;
        }
        let Some(site) = sites.site_producing(ssa, stored) else {
            continue;
        };
        if site.class.0 != b"java/util/HashMap"
            || !site.arguments.is_empty()
            || !matches!(operations.get(site.head), Some(Operation::Allocate { ty }) if ty.0 == b"java/util/HashMap")
            || !matches!(
                operations.get(site.constructor),
                Some(Operation::Invoke(target))
                    if target.kind() == InvokeKind::Special
                        && target.owner() == "java/util/HashMap"
                        && target.name() == "<init>"
                        && target.descriptor() == "()V"
            )
        {
            continue;
        }
        let Some(read) = variable_uses.iter().find(|use_| use_.read.is_some()) else {
            continue;
        };
        let Some(load) = ssa
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .find(|instruction| instruction.bci() == read.bci)
        else {
            continue;
        };
        if !matches!(operations.get(read.bci), Some(Operation::Load { slot }) if *slot == variable.slot())
        {
            continue;
        }
        let Some(loaded) = load
            .writes()
            .iter()
            .find_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
        else {
            continue;
        };
        let [loaded_use] = ssa.value(loaded).uses() else {
            continue;
        };
        let Some(consumer) = loaded_use.bci() else {
            continue;
        };
        if !matches!(
            operations.get(consumer),
            Some(Operation::Invoke(target))
                if target.kind() == InvokeKind::Interface
                    && target.is_interface_reference()
                    && target.owner() == "java/util/Map"
                    && target.name() == "get"
                    && target.descriptor() == "(Ljava/lang/Object;)Ljava/lang/Object;"
        ) || ssa
            .value(stored)
            .uses()
            .iter()
            .any(|usage| usage.bci() != Some(write.bci))
        {
            continue;
        }
        projections.insert(
            variable,
            GenericLocalProjection {
                source_type: "java.util.Map<java.lang.String, java.lang.String>".to_owned(),
                erased: Type::Reference("java.util.HashMap".to_owned()),
                type_index: None,
                allocation_bci: Some(site.head),
            },
        );
    }
    Ok(projections)
}

pub(crate) fn is_map_of_strings(signature: &jarde_reader::signature::SignatureType) -> bool {
    use jarde_reader::signature::{ClassTypeSegment, SignatureType, TypeArgument};
    let SignatureType::Class(class) = signature else {
        return false;
    };
    let [
        ClassTypeSegment {
            binary_name,
            arguments,
        },
    ] = class.segments.as_slice()
    else {
        return false;
    };
    binary_name == b"java/util/Map"
        && matches!(arguments.as_slice(), [TypeArgument::Exact(first), TypeArgument::Exact(second)]
            if is_plain_string(first) && is_plain_string(second))
}

pub(crate) fn is_plain_string(signature: &jarde_reader::signature::SignatureType) -> bool {
    use jarde_reader::signature::{ClassTypeSegment, SignatureType};
    let SignatureType::Class(class) = signature else {
        return false;
    };
    matches!(class.segments.as_slice(), [ClassTypeSegment { binary_name, arguments }] if binary_name == b"java/lang/String" && arguments.is_empty())
}

pub(crate) fn signature_parse_stop(error: ReaderError, at: u32) -> Option<StopReason> {
    match error {
        ReaderError::Cancelled { .. } => Some(StopReason::Cancelled { at: Some(at) }),
        ReaderError::BudgetExceeded {
            dimension,
            limit,
            consumed,
            requested,
        } => Some(StopReason::Budget {
            dimension,
            consumed,
            requested,
            written: 0,
            limit,
            at: Some(at),
        }),
        _ => None,
    }
}

/// Checks the decisions the planner made against the exact access paths it consumed.
///
/// This is deliberately a plan invariant check, not a second AST/name traversal: every access is
/// read from `slot_uses`, every owner is a RegionPath, and a failed check adds the smallest known
/// common owner to the pre-build refusal set.
pub(crate) fn validate_declaration_placements(
    plan: &Declarations,
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    budget: &mut Budget,
) -> Result<Vec<(LocalVariable, RegionPath)>, StopReason> {
    let mut invalid = Vec::new();
    for (variable, placement) in &plan.placements {
        let Some(variable_uses) = uses.get(variable) else {
            invalid.push((*variable, Vec::new()));
            continue;
        };
        let owner = match placement {
            DeclarationPlacement::Local { owner }
            | DeclarationPlacement::Elevated { owner }
            | DeclarationPlacement::Incomplete { owner } => owner,
        };
        let anchor = variable_uses.first().map(|use_| use_.bci);
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, anchor)?;
        let mut covered = true;
        for use_ in variable_uses {
            poll(budget, Some(use_.bci))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(use_.bci),
            )?;
            if !use_
                .path
                .as_ref()
                .is_some_and(|path| path.starts_with(owner))
            {
                covered = false;
                break;
            }
        }
        let consistent = match placement {
            DeclarationPlacement::Local { owner } => {
                covered
                    && variable_uses
                        .iter()
                        .filter(|use_| use_.written.is_some())
                        .min_by_key(|use_| (use_.path.clone(), use_.bci))
                        .is_some_and(|first| first.path.as_ref() == Some(owner))
            }
            DeclarationPlacement::Elevated { owner } => {
                covered
                    && plan.at_region.get(owner).is_some_and(|declared| {
                        declared
                            .iter()
                            .any(|declaration| declaration.variable == *variable)
                    })
                    && variable_uses
                        .iter()
                        .filter(|use_| use_.written.is_some())
                        .min_by_key(|use_| (use_.path.clone(), use_.bci))
                        .is_some_and(|first| first.path.as_ref() != Some(owner))
            }
            DeclarationPlacement::Incomplete { owner } => {
                !plan.at_region.values().any(|declarations| {
                    declarations
                        .iter()
                        .any(|declaration| declaration.variable == *variable)
                }) && plan.incomplete.contains_key(owner)
            }
        };
        if !consistent {
            invalid.push((*variable, owner.clone()));
        }
    }
    Ok(invalid)
}

/// Every local access of this body, grouped by the variable it belongs to.
///
/// A read is recorded where it reads and a write where it writes, with the region path of the block
/// the instruction stands in — the order the regions are written in is the path's own order, which
/// is what makes "the first write" a fact about the method rather than about this walk.
pub(crate) fn slot_uses(
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    paths: &RegionPaths,
    elided_cleanup: &BTreeSet<u32>,
) -> BTreeMap<LocalVariable, Vec<SlotUse>> {
    let mut uses: BTreeMap<LocalVariable, Vec<SlotUse>> = BTreeMap::new();
    for block in ssa.blocks() {
        let path = paths.paths.get(block.block());
        for instruction in block.instructions() {
            if elided_cleanup.contains(&instruction.bci()) {
                continue;
            }
            let path = paths.instruction_paths.get(&instruction.bci()).or(path);
            for (slot, value) in instruction.reads() {
                if let Slot::Local(slot) = slot
                    && let Some(variable) = reuse.variable_at(*slot, instruction.bci())
                {
                    uses.entry(variable).or_default().push(SlotUse {
                        path: path.cloned(),
                        bci: instruction.bci(),
                        read: Some(*value),
                        written: None,
                        stored: None,
                    });
                }
            }
            for (slot, value) in instruction.writes() {
                if let Slot::Local(slot) = slot
                    && let Some(variable) = reuse.variable_at(*slot, instruction.bci())
                {
                    uses.entry(variable).or_default().push(SlotUse {
                        path: path.cloned(),
                        bci: instruction.bci(),
                        read: None,
                        written: Some(*value),
                        stored: store_operand(operations, instruction),
                    });
                }
            }
        }
    }
    uses
}

/// A stack Phi may seed one Boolean local only when its sole store and every subsequent read
/// have an explicit Boolean consumer. The ordinary frame type is `Int` for all int-sized JVM
/// primitives, so this narrow evidence must be established before `decide_types` runs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn short_circuit_local_booleans(
    regions: &[Region],
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    names: &NameTable,
    reuse: &reuse::Plan,
    fields: &field::Plan,
    return_type: Option<&Type>,
    parameters: u16,
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    paths: &RegionPaths,
    budget: &mut Budget,
) -> Result<BTreeSet<LocalVariable>, StopReason> {
    let mut proved = BTreeSet::new();
    let mut pending = regions.iter().collect::<Vec<_>>();
    while let Some(region) = pending.pop() {
        poll(budget, region.blocks().first().map(|block| block.bci()))?;
        match region {
            Region::ShortCircuitValue {
                consumer_bci, tail, ..
            } => {
                pending.extend(tail.iter());
                if !matches!(operations.get(*consumer_bci), Some(Operation::Store { .. })) {
                    continue;
                }
                let ShortCircuitValueAttempt::Proved(proof) = prove_short_circuit_value(
                    region,
                    canonical,
                    ssa,
                    operations,
                    return_type,
                    budget,
                )?
                else {
                    continue;
                };
                let ShortCircuitConsumer::Local(slot, written) = proof.consumer else {
                    continue;
                };
                if let Some(variable) = proves_boolean_local_store(
                    slot,
                    written,
                    proof.phi,
                    proof.consumer_bci,
                    ssa,
                    operations,
                    names,
                    reuse,
                    fields,
                    return_type,
                    parameters,
                    uses,
                    paths,
                    budget,
                )? {
                    proved.insert(variable);
                }
            }
            Region::Sequence { regions } | Region::Loop { body: regions, .. } => {
                pending.extend(regions);
            }
            Region::If {
                then_arm, else_arm, ..
            } => {
                pending.extend([then_arm.as_ref(), else_arm.as_ref()]);
                // One comparison selecting between the same `1`/`0` literals is the one-test
                // shape of the same bounded Phi/Store graph the short-circuit regions prove, and
                // the ordinary fold already proves it for its own presentation. When that store
                // feeds the same named, single-write, all-Boolean-reads discipline, its local
                // seeds `boolean` here too — so a flag the chain stores beside a concat-consumed
                // one spells `boolean` on both sides of the same statement sequence.
                if let Some(variable) = proves_conditional_store_boolean(
                    region,
                    canonical,
                    ssa,
                    operations,
                    names,
                    reuse,
                    fields,
                    return_type,
                    parameters,
                    uses,
                    paths,
                    budget,
                )? {
                    proved.insert(variable);
                }
            }
            Region::CompoundIf {
                then_arm, else_arm, ..
            } => {
                pending.extend([then_arm.as_ref(), else_arm.as_ref()]);
            }
            Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
                pending.extend(groups.iter().map(|group| group.arm.as_ref()));
            }
            Region::Try { body, catches, .. } => {
                pending.push(body);
                pending.extend(catches.iter().map(|clause| clause.body()));
            }
            Region::Guard {
                body,
                finally_body,
                enclosing_catch,
                ..
            } => {
                if let Some(body) = body {
                    pending.push(body);
                }
                if let Some(cleanup) = finally_body {
                    pending.push(cleanup);
                }
                if let Some(clause) = enclosing_catch {
                    pending.push(clause.body());
                }
            }
            Region::Straight { .. }
            | Region::TwoExitReturn { .. }
            | Region::SharedTailEarlyReturn { .. }
            | Region::Fallback { .. }
            | Region::LoopBreak { .. }
            | Region::LoopContinue { .. }
            | Region::SwitchBreak { .. }
            | Region::GuardedTypeSwitch { .. }
            | Region::EntrySplitLoop { .. } => {}
        }
    }
    Ok(proved)
}

/// The store one bounded conditional-value Phi feeds, and the one local it seeds `boolean`.
///
/// This is the single discipline behind the pass's two store shapes: the exact `1`/`0` graph is
/// proved by the shape's own rule (a short-circuit region's [`ShortCircuitConsumer::Local`], or
/// the ordinary one-test fold), and what remains is one named, single-write local whose every
/// reachable read is an explicit Boolean consumer. The write must be the shape's own consumer, the
/// declaration must live in the region the accesses share, and nothing else is followed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn proves_boolean_local_store(
    slot: u16,
    written: ValueId,
    phi: ValueId,
    at: u32,
    ssa: &SsaTable,
    operations: &Operations,
    names: &NameTable,
    reuse: &reuse::Plan,
    fields: &field::Plan,
    return_type: Option<&Type>,
    parameters: u16,
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    paths: &RegionPaths,
    budget: &mut Budget,
) -> Result<Option<LocalVariable>, StopReason> {
    let Some(variable) = reuse.variable_at(slot, at) else {
        return Ok(None);
    };
    if slot < parameters
        || names.text(variable).is_none()
        || !matches!(ssa.value(written).def(), Definition::Instruction { bci, .. } if *bci == at)
        || ssa.value(written).replaced_by().is_some()
    {
        return Ok(None);
    }
    let Some(accesses) = uses.get(&variable) else {
        return Ok(None);
    };
    let writes = accesses
        .iter()
        .filter(|access| access.written.is_some())
        .collect::<Vec<_>>();
    let [write] = writes.as_slice() else {
        return Ok(None);
    };
    if declaration_region(accesses, paths).is_none()
        || write.bci != at
        || write.written != Some(written)
        || write.stored != Some(phi)
        // This first Store consumer only claims a declaration in its own region.
        // A read in another lexical region needs an independently proved elevated
        // assignment and is conservatively left to a later scope change.
        || accesses.iter().any(|access| access.path != write.path)
    {
        return Ok(None);
    }
    let reads = accesses
        .iter()
        .filter(|access| access.read.is_some())
        .collect::<Vec<_>>();
    let direct_readers = ssa
        .value(written)
        .uses()
        .iter()
        .filter_map(|reader| reader.bci())
        .collect::<BTreeSet<_>>();
    let read_bcis = reads
        .iter()
        .map(|access| access.bci)
        .collect::<BTreeSet<_>>();
    // A later join can carry this slot's one value through a **trivial** merge: a Phi whose every
    // input is this value and that the SSA already replaced by it. It states no second consumer —
    // the same tolerance the proved instance-field consumer applies to its receiver — so the
    // closed use chain counts the instruction readers (`direct_readers`) and asks the block-level
    // uses to be exactly such merges.
    let trivial_merges: BTreeSet<_> = ssa
        .phis()
        .iter()
        .filter(|merge| {
            merge.slot() == Slot::Local(slot)
                && ssa.value(merge.value()).replaced_by() == Some(written)
                && merge
                    .inputs()
                    .iter()
                    .all(|input| matches!(input, PhiInput::Value(value) if *value == written))
        })
        .map(|merge| merge.block())
        .collect();
    if reads.is_empty()
        || reads.len() != read_bcis.len()
        || direct_readers != read_bcis
        || !ssa
            .value(written)
            .uses()
            .iter()
            .filter(|use_| use_.bci().is_none())
            .all(|use_| trivial_merges.contains(use_.block()))
        || reads.iter().any(|access| {
            access.bci <= at
                || access.read != Some(written)
                || reuse.variable_at(slot, access.bci) != Some(variable)
        })
    {
        return Ok(None);
    }
    for access in reads {
        poll(budget, Some(access.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(access.bci),
        )?;
        let Some(load) = instruction_at(ssa, access.bci) else {
            return Ok(None);
        };
        let Some(Operation::Load { slot: load_slot }) = operations.get(access.bci) else {
            return Ok(None);
        };
        let [(Slot::Stack(_), loaded)] = load.writes() else {
            return Ok(None);
        };
        if *load_slot != slot
            || !matches!(load.opcode(), 0x15 | 0x1a..=0x1d)
            || load.reads() != [(Slot::Local(slot), written)]
        {
            return Ok(None);
        }
        let [reader] = ssa.value(*loaded).uses() else {
            return Ok(None);
        };
        let Some(consumer_bci) = reader.bci() else {
            return Ok(None);
        };
        let Some(consumer) = instruction_at(ssa, consumer_bci) else {
            return Ok(None);
        };
        // A concatenation's `append(Z)` reads its receiver and its operand: the loaded local is
        // the overload's one value, on top of the builder the chain allocated. The SSA read list
        // states the stack top first, so the loaded value is matched by identity among the stack
        // reads, not by position; the one-read positions (`putstatic Z`, `ireturn Z`) read the
        // value alone and match the same way.
        let reads_the_loaded_value = !consumer.reads().is_empty()
            && consumer
                .reads()
                .iter()
                .all(|(slot, _)| matches!(slot, Slot::Stack(_)))
            && consumer.reads().iter().any(|(_, value)| *value == *loaded);
        if !reads_the_loaded_value {
            return Ok(None);
        }
        let boolean_position = match (consumer.opcode(), operations.get(consumer_bci)) {
            (
                0xb3,
                Some(Operation::Field {
                    access: FieldAccess::Write,
                    is_static: true,
                    descriptor,
                    ..
                }),
            ) if descriptor.0.as_slice() == b"Z" => fields
                .claim(consumer_bci)
                .is_some_and(|(_, shape)| shape.value == Some(*loaded)),
            (0xac, Some(Operation::Return)) => return_type == Some(&Type::Boolean),
            // The one concatenation overload that consumes a `boolean` directly: javac 8 lowers
            // `flag + text` to `StringBuilder.append:(Z)Ljava/lang/StringBuilder;` (and the
            // `StringBuffer` spelling of the same chain), with the loaded local as the operand.
            (0xb6, Some(Operation::Invoke(target)))
                if (target.owner() == "java/lang/StringBuilder"
                    && target.name() == "append"
                    && target.descriptor() == "(Z)Ljava/lang/StringBuilder;")
                    || (target.owner() == "java/lang/StringBuffer"
                        && target.name() == "append"
                        && target.descriptor() == "(Z)Ljava/lang/StringBuffer;") =>
            {
                true
            }
            // A branch that tests the loaded value reads it at its condition position: javac lowers
            // `b ? x : y`, the statement `if (b)` and the loop `while (b)` to an `ifeq`/`ifne` on
            // the local's own load. The load keeps the position it already has — the branch is its
            // consumer, so nothing is reordered — and the arms it selects between are the existing
            // conditional-value and statement presentations'. The two zero-tests are named by
            // identity, so a numeric branch (`iflt`, `ifgt`) on the same load states no boolean
            // position and keeps its refusal.
            (
                0x99 | 0x9a,
                Some(Operation::Comparison {
                    op: CompareOp::JumpIfZero | CompareOp::JumpIfNotZero,
                    ..
                }),
            ) => true,
            _ => false,
        };
        if !boolean_position {
            return Ok(None);
        }
    }
    Ok(Some(variable))
}

/// Seeds `boolean` for the one-test conditional store a fold proves, when it meets
/// [`proves_boolean_local_store`]'s discipline. The fold's own proof is the same bounded
/// `1`/`0` graph the short-circuit regions prove; a store that is not the fold's one consumer,
/// or a candidate whose join stores nothing this run names, states nothing here.
#[allow(clippy::too_many_arguments)]
pub(crate) fn proves_conditional_store_boolean(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    names: &NameTable,
    reuse: &reuse::Plan,
    fields: &field::Plan,
    return_type: Option<&Type>,
    parameters: u16,
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    paths: &RegionPaths,
    budget: &mut Budget,
) -> Result<Option<LocalVariable>, StopReason> {
    let Region::If {
        join: Some(join), ..
    } = region
    else {
        return Ok(None);
    };
    // Cheap pre-filter before the proof bills anything: the shape this seeds is a stack Phi the
    // join stores into a local. A join with no live stack Phi (arms merging locals only, a void
    // arm pair) states no conditional store and owes no proof charge.
    let Some(first) = ssa
        .block(join)
        .and_then(|block| block.instructions().first())
    else {
        return Ok(None);
    };
    if !matches!(first.opcode(), 0x36 | 0x3b..=0x3e)
        || !ssa.phis().iter().any(|phi| {
            phi.block() == join
                && matches!(phi.slot(), Slot::Stack(_))
                && ssa.value(phi.value()).replaced_by().is_none()
        })
    {
        return Ok(None);
    }
    let ConditionalValueAttempt::Proved(proof) =
        prove_conditional_value(region, canonical, ssa, operations, budget)?
    else {
        return Ok(None);
    };
    let at = proof.consumer_bci;
    let Some(instruction) = instruction_at(ssa, at) else {
        return Ok(None);
    };
    let Some(Operation::Store { slot }) = operations.get(at) else {
        return Ok(None);
    };
    // The store's own SSA write is the store's output value; the fold's Phi reaches it as the
    // stack operand the store reads, exactly like the region store the SCV shape proves.
    let Some(written) = (match instruction.writes() {
        [(Slot::Local(written_slot), value)] if written_slot == slot => Some(*value),
        _ => None,
    }) else {
        return Ok(None);
    };
    if proof.join.bci() > at
        || !matches!(instruction.reads(), [(Slot::Stack(_), value)] if *value == proof.phi)
    {
        return Ok(None);
    }
    proves_boolean_local_store(
        *slot,
        written,
        proof.phi,
        at,
        ssa,
        operations,
        names,
        reuse,
        fields,
        return_type,
        parameters,
        uses,
        paths,
        budget,
    )
}

/// The write one variable's type is decided from, and the values that state it.
pub(crate) struct FirstWrite {
    /// The write's own bytecode index: the anchor a declaration or a refusal is written under.
    pub(crate) at: u32,
    /// The value the slot takes.
    pub(crate) written: ValueId,
    /// The value the writing instruction **reads** as the one it stores, when the two differ: it is
    /// this value — not the slot's own — whose evidence states what the variable holds.
    pub(crate) stored: ValueId,
}

/// Decides every variable's type once, from a finite list of evidence, before a statement exists.
///
/// The evidence is a closed list, and nothing is followed anywhere else:
///
/// * a **descriptor** fact about the value a variable's first write stores: a `Z` parameter slot's
///   load, a call whose callee descriptor returns `Z`, a field read a `field@1` claim states is `Z`
///   ([`boolean_proof`]) — for a parameter variable, its own descriptor is that same fact, read
///   directly;
/// * a **read of another variable this plan decided boolean**, one read and one hop: a variable whose
///   first write stores such a read is boolean too, and a chain of copies therefore reaches a
///   fixpoint. Nothing else is followed by this copy propagation: a store's own value and a value
///   two definitions away state nothing without a separate proof;
/// * a **bounded short-circuit Phi/Store proof** from [`short_circuit_local_booleans`]: the exact
///   1/0 graph, unique `istore`, one named local and all its reachable reads at explicit Boolean
///   consumers form one initiating seed before this type decision runs. The same discipline seeds
///   the one-test shape of that graph (`proves_conditional_store_boolean`): a fold whose store
///   meets the identical named, single-write, all-Boolean-reads chain — including the
///   concatenation's own `append(Z)` operand position;
/// * a **direct char producer** and every physical write: at least one exact `C` call, field,
///   entry-parameter load or `i2c`, with all other writes restricted to such producers or literals
///   in `0..=65535`, can refine a non-parameter local to `char`;
/// * **complete reference producer bounds**, including null, copies, phis and array elements,
///   reconciled with all writes and descriptor uses by [`legalize_reference_locals`];
/// * the **frame's type** for the value a variable's first write stores is the fallback. Frames
///   state one slot shape for the four int-sized primitives;
/// * **nothing else**: an isolated `0`/`1` literal is refused as *initiating* evidence (a fresh local
///   states no type, so `int x = 0;` and `boolean c = true;` are the same bytes), and it adapts to
///   `true`/`false` only where the target is already decided boolean — which is how the consumers
///   spell it, not a decision of this pass.
///
/// Incompatible JVM kinds, unsupported Boolean writes and an absent unique reference solution
/// become [`Decided::Unknown`] before a statement exists. First-write frame/guard answers below
/// are provisional for references and are replaced by the complete reference solution.
///
/// Boolean copy propagation runs on a worklist to a fixpoint, so a chain is decided the same way
/// whatever order the variables are met in, and every queue entry is billed and polled against the
/// run's own budget and cancellation before it is processed. The queue holds each variable at most
/// once, so the pass is bounded by the variables' own write count.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decide_types(
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    regions: &[Region],
    resource_slots: &BTreeSet<u16>,
    has_exception_handlers: bool,
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    parameters: u16,
    has_receiver: bool,
    parameter_types: &BTreeMap<u16, Type>,
    return_type: Option<&Type>,
    fields: &field::Plan,
    short_circuit_booleans: &BTreeSet<LocalVariable>,
    catch_parameters: &BTreeMap<RegionPath, (u16, CanonicalBlockId)>,
    runtime_release: u16,
    reference_relations: &[crate::report::ReferenceRelationInput],
    budget: &mut Budget,
) -> Result<BTreeMap<LocalVariable, Decided>, StopReason> {
    // The write each variable's type is decided from: the first one in method order, which is the
    // write both declaration paths read today.
    let mut first: BTreeMap<LocalVariable, FirstWrite> = BTreeMap::new();
    let mut char_candidates = BTreeSet::new();
    for (variable, variable_uses) in uses {
        let mut first_use: Option<&SlotUse> = None;
        let mut has_char_source = false;
        let mut all_char_writes_supported = true;
        let mut complete_paths = true;
        for use_ in variable_uses {
            let Some(written) = use_.written else {
                continue;
            };
            // A local proof examines every physical write of this variable, including its
            // placement path and the value actually stored. Bill the write before reading it.
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(use_.bci),
            )?;
            poll(budget, Some(use_.bci))?;
            complete_paths &= use_.path.is_some();
            if variable.slot() >= parameters {
                let stored = use_.stored.unwrap_or(written);
                let is_char_source = local_value_has_char_source(
                    stored,
                    ssa,
                    operations,
                    parameter_types,
                    parameters,
                    budget,
                )?;
                has_char_source |= is_char_source;
                all_char_writes_supported &=
                    is_char_source || local_value_is_char_literal(stored, ssa, operations);
            }
            let earlier = first_use.is_none_or(|first| {
                (use_.path.clone(), use_.bci) < (first.path.clone(), first.bci)
            });
            if earlier {
                first_use = Some(use_);
            }
        }
        let Some(use_) = first_use else {
            continue;
        };
        let Some(written) = use_.written else {
            continue;
        };
        let stored = use_.stored.unwrap_or(written);
        if variable.slot() >= parameters
            && complete_paths
            && has_char_source
            && all_char_writes_supported
        {
            char_candidates.insert(*variable);
        }
        first.insert(
            *variable,
            FirstWrite {
                at: use_.bci,
                written,
                stored,
            },
        );
    }
    // The variables whose first writes have complete boolean evidence. A bitwise expression needs
    // two boolean operands and at least one descriptor/decided-local seed; its literal operands are
    // admitted only after that seed exists.
    let mut boolean_variables: BTreeSet<LocalVariable> = BTreeSet::new();
    let mut queue: VecDeque<LocalVariable> = VecDeque::new();
    for (variable, write) in &first {
        let descriptor_seed = variable.slot() < parameters
            && matches!(parameter_types.get(&variable.slot()), Some(Type::Boolean));
        let expression_proof = if descriptor_seed {
            true
        } else {
            let is_boolean_local = |value, at| {
                read_variable(ssa, operations, reuse, value, at)
                    .is_some_and(|dependency| boolean_variables.contains(&dependency))
            };
            let mut visit = |at| charge_bitwise_proof_node(operations, at, budget);
            let mut context = BooleanProofContext {
                ssa,
                operations,
                parameter_types,
                fields,
                is_boolean_local,
                visit: &mut visit,
            };
            boolean_proof(
                &mut context,
                write.stored,
                write.at,
                0,
                &mut BTreeMap::new(),
            )?
            .has_seed()
        };
        if (expression_proof || short_circuit_booleans.contains(variable))
            && boolean_variables.insert(*variable)
        {
            queue.push_back(*variable);
        }
    }
    // Which locals can affect each first-write proof. For a bitwise value the walk follows only its
    // nested bitwise operands; the queue later retries the entire proof after one dependency becomes
    // boolean, so seeing one boolean child cannot bless a mixed boolean/integer pair.
    let mut readers: BTreeMap<LocalVariable, BTreeSet<LocalVariable>> = BTreeMap::new();
    {
        let mut context = BitwiseDependencyContext {
            ssa,
            operations,
            reuse,
            budget,
        };
        for (variable, write) in &first {
            let mut dependencies = BTreeSet::new();
            context.collect(
                write.stored,
                write.at,
                0,
                &mut BTreeSet::new(),
                &mut dependencies,
            )?;
            for read in dependencies {
                readers.entry(read).or_default().insert(*variable);
            }
        }
    }
    // The fixpoint the two spreads share: the copy chain's own reads, then the accumulate counters
    // the change's own rule admits (`recover-boolean-int-bitwise-operands`). A counter the second
    // admits is evidence for the first, and a variable the first admits can be the sibling a
    // counter's bitwise update reads, so neither runs once and stops.
    loop {
        while let Some(variable) = queue.pop_front() {
            let Some(write) = first.get(&variable) else {
                continue;
            };
            // The work this entry pays for is the decision it spreads; the entry's own write BCI is
            // where a run that cannot afford it stops, exactly as the statements bill their own.
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(write.at))?;
            poll(budget, Some(write.at))?;
            for reader in readers.get(&variable).into_iter().flatten() {
                let Some(candidate) = first.get(reader) else {
                    continue;
                };
                if boolean_variables.contains(reader) {
                    continue;
                }
                let proof = {
                    let is_boolean_local = |value, at| {
                        read_variable(ssa, operations, reuse, value, at)
                            .is_some_and(|dependency| boolean_variables.contains(&dependency))
                    };
                    let mut visit = |at| charge_bitwise_proof_node(operations, at, budget);
                    let mut context = BooleanProofContext {
                        ssa,
                        operations,
                        parameter_types,
                        fields,
                        is_boolean_local,
                        visit: &mut visit,
                    };
                    boolean_proof(
                        &mut context,
                        candidate.stored,
                        candidate.at,
                        0,
                        &mut BTreeMap::new(),
                    )?
                };
                if proof.has_seed() && boolean_variables.insert(*reader) {
                    queue.push_back(*reader);
                }
            }
        }
        let mut admitted = false;
        for variable in first.keys() {
            if boolean_variables.contains(variable) {
                continue;
            }
            let Some(accesses) = uses.get(variable) else {
                continue;
            };
            if accumulates_boolean(
                *variable,
                accesses,
                ssa,
                operations,
                reuse,
                parameter_types,
                fields,
                return_type,
                parameters,
                resource_slots,
                has_exception_handlers,
                &boolean_variables,
                budget,
            )? && boolean_variables.insert(*variable)
            {
                queue.push_back(*variable);
                admitted = true;
            }
        }
        if !admitted {
            break;
        }
    }
    // This lazy full-method census can trigger a candidate from an exact Object store omitted
    // from SlotUse (for example, a cleanup access). Keep each reuse owner, including None, so a
    // candidate with ambiguous attribution fails conservatively. Reuse the census for later
    // locals instead of rescanning the instruction stream for each candidate.
    let mut physical_object_write_cache: PhysicalObjectWriteCache = None;
    // The decision every consumer reads: the descriptor's boolean for a parameter, the propagated
    // boolean for a variable a read proved one, and otherwise the frame's own type for the value
    // the first write stores.
    let mut decided: BTreeMap<LocalVariable, Decided> = BTreeMap::new();
    for (variable, write) in &first {
        let decision = if variable.slot() < parameters {
            // A parameter's type is the signature's, not the frames': the descriptor states it, and
            // a body's write cannot widen it.
            match parameter_types.get(&variable.slot()) {
                Some(ty) => Decided::Type(ty.clone()),
                None => continue,
            }
        } else if boolean_variables.contains(variable) {
            Decided::Type(Type::Boolean)
        } else {
            let mut nullable_type = None;
            // A proved flag conditional is its local's boolean evidence: the Guard certificate
            // pins the slot to one `false` initialisation, exactly one later `true` store and
            // the two `iload` branches, so the decision needs no descriptor of its own.
            for region in regions {
                collect_guards(region, &mut |region| {
                    if let Region::Guard { plan, .. } = region
                        && let guard::Shape::FlagConditionalFinally { flag_slot, .. } = plan.shape()
                        && variable.slot() == *flag_slot
                        && write.at < plan.body().0
                    {
                        nullable_type = Some(Type::Boolean);
                    }
                });
            }
            if nullable_type.is_none() {
                // The proved local-null conditional's lead stores `null` into the slot its
                // cleanup branches on: the statement's own writes say nothing about the type,
                // and the body's same-slot assignments are the declared type's one evidence.
                for region in regions {
                    collect_guards(region, &mut |region| {
                        if let Region::Guard { plan, .. } = region
                            && let guard::Shape::LocalNullConditionalFinally { slot, .. } =
                                plan.shape()
                            && variable.slot() == *slot
                            && write.at < plan.body().0
                        {
                            nullable_type = uses
                                .get(variable)
                                .into_iter()
                                .flatten()
                                .find(|use_| {
                                    use_.written.is_some()
                                        && plan.body().0 <= use_.bci
                                        && use_.bci < plan.body().1
                                })
                                .and_then(|use_| use_.written)
                                .and_then(|value| {
                                    written_type(ssa, operations, value).ok().flatten()
                                });
                        }
                    });
                }
            }
            if nullable_type.is_none() {
                // The segmented null-lead's lead stores `null` into the slot its three copies'
                // arguments read: the body's same-slot assignment is the declared type's one
                // evidence, exactly the local-null conditional's reading.
                for region in regions {
                    collect_guards(region, &mut |region| {
                        if let Region::Guard { plan, .. } = region
                            && let guard::Shape::SegmentedNullLeadFinally { slot, .. } =
                                plan.shape()
                            && variable.slot() == *slot
                            && write.at < plan.body().0
                        {
                            nullable_type = uses
                                .get(variable)
                                .into_iter()
                                .flatten()
                                .find(|use_| {
                                    use_.written.is_some()
                                        && plan.body().0 <= use_.bci
                                        && use_.bci < plan.body().1
                                })
                                .and_then(|use_| use_.written)
                                .and_then(|value| {
                                    written_type(ssa, operations, value).ok().flatten()
                                });
                        }
                        // The segmented null-lead's saved return starts at the early literal's
                        // own store, whose value says nothing: the normal return's producer
                        // store is the declared type's one evidence, and the certificate owns
                        // both stores by BCI.
                        if let Region::Guard { plan, .. } = region
                            && let guard::Shape::SegmentedNullLeadFinally {
                                returns: [(early_save, _), (normal_save, _)],
                                ..
                            } = plan.shape()
                            && write.at == *early_save
                        {
                            nullable_type = uses
                                .get(variable)
                                .into_iter()
                                .flatten()
                                .find(|use_| use_.written.is_some() && use_.bci == *normal_save)
                                .and_then(|use_| use_.written)
                                .and_then(|value| {
                                    written_type(ssa, operations, value).ok().flatten()
                                });
                        }
                    });
                }
            }
            if nullable_type.is_none() {
                // The null-lead straight finally's lead stores `null` into the slot its cleanup
                // call reads, with the same silence about the type: the statement's own writes
                // say nothing, and the body's same-slot assignment is the declared type's one
                // evidence — the same reading the local-null conditional's certificate proved.
                // A lead this shape carries is one statement, and a local store inside it is
                // always that initialisation (the field-assignment lead writes a field, not a
                // local), so no other plan of this shape answers here.
                for region in regions {
                    collect_guards(region, &mut |region| {
                        if let Region::Guard { plan, .. } = region
                            && let guard::Shape::Finally {
                                completion: guard::FinallyCompletion::SavedReturn { .. },
                                ..
                            } = plan.shape()
                            && plan.lead().0 <= write.at
                            && write.at < plan.lead().1
                        {
                            nullable_type = uses
                                .get(variable)
                                .into_iter()
                                .flatten()
                                .find(|use_| {
                                    use_.written.is_some()
                                        && plan.body().0 <= use_.bci
                                        && use_.bci < plan.body().1
                                })
                                .and_then(|use_| use_.written)
                                .and_then(|value| {
                                    written_type(ssa, operations, value).ok().flatten()
                                });
                        }
                    });
                }
            }
            // The frames' reading of the value, or — where they state only an unknown reference — the
            // array a creation of this very body built (P3 2b): a `newarray`'s frame entry states no
            // name, and the instruction's own element type is what types the local it filled.
            let specialized_type = match nullable_type {
                Some(ty) => Some(ty),
                None => constructor_predicate_local_type(
                    variable,
                    uses.get(variable).map(Vec::as_slice).unwrap_or(&[]),
                    regions,
                    ssa,
                    operations,
                    return_type,
                    budget,
                )?,
            };
            let inferred_type = match specialized_type {
                Some(ty) => Some(ty),
                None if char_candidates.contains(variable) => Some(Type::Char),
                None => null_leading_reference_type(
                    write,
                    uses.get(variable).map(Vec::as_slice).unwrap_or(&[]),
                    ssa,
                    operations,
                    budget,
                )?,
            };
            match inferred_type {
                Some(ty) => Decided::Type(ty),
                None => match written_type(ssa, operations, write.written) {
                    Ok(Some(ty)) => {
                        let accesses = uses.get(variable).map(Vec::as_slice).unwrap_or(&[]);
                        match local_reference_write_compatibility(
                            *variable,
                            write,
                            &ty,
                            accesses,
                            resource_slots,
                            has_exception_handlers,
                            parameters,
                            &mut physical_object_write_cache,
                            ssa,
                            operations,
                            reuse,
                            return_type,
                            budget,
                        )? {
                            None => Decided::Type(ty),
                            Some(decision) => decision,
                        }
                    }
                    Ok(None) => Decided::Unknown(NoType::NoFrameEntry),
                    Err(name) => Decided::Unknown(NoType::Unspellable(name)),
                },
            }
        };
        let decision = match decision {
            Decided::Type(declared) => {
                let mut conflict = None;
                for use_ in uses.get(variable).into_iter().flatten() {
                    let Some(written) = use_.written else {
                        continue;
                    };
                    poll(budget, Some(use_.bci))?;
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(use_.bci),
                    )?;
                    // A caught value has its own handler header and does not inherit the ordinary
                    // local that occupied this slot on the normal predecessor. The existing
                    // catch/guard proof decides whether that header can be presented.
                    if use_.stored.is_some_and(|stored| {
                        matches!(ssa.value(stored).def(), Definition::Caught { .. })
                    }) {
                        continue;
                    }
                    // A catch header may reuse a normal-flow slot. Keep the proof tied to the
                    // exact recovered clause, then pay for the handler-ID block lookup before
                    // touching the SSA block table. Only its first instruction can bind the slot.
                    if !catch_parameters.is_empty()
                        && let Some(path) = use_.path.as_ref()
                        && let Some((slot, handler)) = catch_parameters.get(path).or_else(|| {
                            catch_parameters
                                .iter()
                                .find(|(clause_path, (slot, handler))| {
                                    path.starts_with(clause_path)
                                        && *slot == variable.slot()
                                        && use_.bci == handler.bci()
                                })
                                .map(|(_, entry)| entry)
                        })
                        && *slot == variable.slot()
                        && use_.bci == handler.bci()
                        && matches!(operations.get(use_.bci), Some(Operation::Store { slot: operation_slot }) if operation_slot == slot)
                        && let (Some(stored), Some(written_value)) = (use_.stored, use_.written)
                        && matches!(
                            ssa.value(stored).def(),
                            Definition::Phi { block, slot: phi_slot }
                                if block == handler && *phi_slot == Slot::Stack(0)
                        )
                    {
                        let handler_lookup_cost = u64::try_from(ssa.blocks().len())
                            .unwrap_or(u64::MAX)
                            .saturating_add(4);
                        charge(
                            budget,
                            CountedBudgetDimension::AnalysisSteps,
                            handler_lookup_cost,
                            Some(use_.bci),
                        )?;
                        poll(budget, Some(use_.bci))?;
                        if ssa
                            .block(handler)
                            .and_then(|block| block.instructions().first())
                            .is_some_and(|instruction| {
                                instruction.bci() == handler.bci()
                                    && instruction.reads().len() == 1
                                    && instruction.reads().first().is_some_and(
                                        |(read_slot, value)| {
                                            *read_slot == Slot::Stack(0) && *value == stored
                                        },
                                    )
                                    && instruction.writes().len() == 1
                                    && instruction.writes().first().is_some_and(
                                        |(write_slot, value)| {
                                            *write_slot == Slot::Local(*slot)
                                                && *value == written_value
                                        },
                                    )
                            })
                        {
                            continue;
                        }
                    }
                    if let Ok(Some(observed)) = written_type(ssa, operations, written)
                        && !matches!(
                            (&declared, &observed),
                            (
                                Type::Boolean | Type::Byte | Type::Short | Type::Char | Type::Int,
                                Type::Boolean | Type::Byte | Type::Short | Type::Char | Type::Int
                            ) | (Type::Long, Type::Long)
                                | (Type::Float, Type::Float)
                                | (Type::Double, Type::Double)
                                | (Type::Reference(_), Type::Reference(_))
                        )
                    {
                        conflict = Some(NoType::ConflictingWrites {
                            first: write.at,
                            later: use_.bci,
                            declared: declared.clone(),
                            observed,
                        });
                        break;
                    }
                    // This certificate already checked the sole physical store and its complete
                    // 0/1 phi. The scalar expression proof below intentionally does not re-prove
                    // that control-flow graph as a tree.
                    if declared == Type::Boolean && !short_circuit_booleans.contains(variable) {
                        let is_boolean_local = |value, at| {
                            read_variable(ssa, operations, reuse, value, at)
                                .is_some_and(|dependency| boolean_variables.contains(&dependency))
                        };
                        let mut visit = |at| charge_bitwise_proof_node(operations, at, budget);
                        let mut context = BooleanProofContext {
                            ssa,
                            operations,
                            parameter_types,
                            fields,
                            is_boolean_local,
                            visit: &mut visit,
                        };
                        if !boolean_proof(
                            &mut context,
                            use_.stored.unwrap_or(written),
                            use_.bci,
                            0,
                            &mut BTreeMap::new(),
                        )?
                        .is_boolean()
                        {
                            conflict = Some(match written_type(ssa, operations, written) {
                                Ok(Some(observed)) => NoType::ConflictingWrites {
                                    first: write.at,
                                    later: use_.bci,
                                    declared: Type::Boolean,
                                    observed,
                                },
                                Ok(None) => NoType::NoFrameEntry,
                                Err(name) => NoType::Unspellable(name),
                            });
                            break;
                        }
                    }
                }
                conflict.map_or(Decided::Type(declared), Decided::Unknown)
            }
            unknown => unknown,
        };
        decided.insert(*variable, decision);
    }
    legalize_reference_locals(
        uses,
        ssa,
        operations,
        reuse,
        parameters,
        has_receiver,
        parameter_types,
        return_type,
        resource_slots,
        runtime_release,
        reference_relations,
        &mut decided,
        budget,
    )?;
    Ok(decided)
}

/// Reconcile complete producer bounds and descriptor requirements before any statement exists.
/// Copies constrain the declared types at both ends; a value's narrower frame type cannot stand
/// in for the source variable that Java will actually read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn legalize_reference_locals(
    uses: &BTreeMap<LocalVariable, Vec<SlotUse>>,
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    parameters: u16,
    has_receiver: bool,
    parameter_types: &BTreeMap<u16, Type>,
    return_type: Option<&Type>,
    resource_slots: &BTreeSet<u16>,
    runtime_release: u16,
    relations: &[crate::report::ReferenceRelationInput],
    decided: &mut BTreeMap<LocalVariable, Decided>,
    budget: &mut Budget,
) -> Result<(), StopReason> {
    use crate::assignability::{reference_constraints, reference_intrinsically_assignable};
    let mut facts = BTreeMap::new();
    let mut relation_outcomes = BTreeMap::<u32, Vec<crate::report::ReferenceRelation>>::new();
    for relation in relations {
        poll(budget, Some(relation.bci))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(relation.bci),
        )?;
        facts
            .entry((
                relation.bci,
                relation.source.as_str(),
                relation.target.as_str(),
            ))
            .and_modify(|valid| *valid &= relation.relation.is_assignable(runtime_release))
            .or_insert(relation.relation.is_assignable(runtime_release));
        if !relation.relation.is_assignable(runtime_release) {
            let outcomes = relation_outcomes.entry(relation.bci).or_default();
            if !outcomes.contains(&relation.relation) {
                outcomes.push(relation.relation);
            }
        }
    }
    let assignable = |source: &str, target: &str, at: u32| {
        reference_intrinsically_assignable(source, target)
            || facts.get(&(at, source, target)).copied().unwrap_or(false)
    };
    // Missing platform relations collected at the call sites (`ReferenceRelationInput`) are
    // recorded under the invocation's own bci, while every judgment this planner makes queries
    // under a store/load bci — the exact keys can never meet. The main-line ruling restores the
    // planner's contract: a declaration stands on its write types, and a use-site conversion is
    // refused at the call site, by its own verbatim sentence. A Missing relation authorizes no
    // conversion, but it is absent evidence, not a negative one — it must not veto the
    // declaration either. `Incompatible` is a judgment, not an absence, and still refuses a
    // candidate; `Ambiguous`/`Unknown` keep the pre-existing strict treatment.
    let missing_relations = |source: &str, target: &str| {
        relations.iter().any(|relation| {
            matches!(relation.relation, crate::report::ReferenceRelation::Missing)
                && relation.source.as_str() == source
                && relation.target.as_str() == target
        })
    };
    let constraints = reference_constraints(ssa, operations, return_type, has_receiver, budget)
        .map_err(|error| crate::stop::stop_from_error(budget, error, None))?;
    // The receiver is a fact the frames state on the slot-0 entry, and the bounds graph holds its
    // spelled type. A copy from the receiver constrains its target exactly like a parameter
    // descriptor does: without seeding it here, every `local = this` copy loses the one producer
    // its domain had and the target is decided unknown with no relations.
    let receiver_domain = if has_receiver {
        let mut names = BTreeSet::new();
        for (id, value) in ssa.values_with_ids() {
            poll(budget, None)?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
            if matches!(
                value.def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            ) && let Some(bound) = constraints.bounds.types_of(id)
            {
                names.extend(bound.map(str::to_owned));
            }
        }
        names
    } else {
        BTreeSet::new()
    };
    let mut domains = BTreeMap::<LocalVariable, BTreeSet<String>>::new();
    let mut first_store = BTreeMap::new();
    let mut copies = Vec::new();
    for (variable, accesses) in uses {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        if matches!(decided.get(variable), Some(Decided::Unknown(NoType::ConflictingWrites { declared, observed, .. }))
            if matches!(declared, Type::Reference(_)) != matches!(observed, Type::Reference(_)))
            || matches!(
                decided.get(variable),
                Some(Decided::Unknown(NoType::Unspellable(_)))
            )
        {
            continue;
        }
        // A catch or resource header owns its declaration and is checked by its existing scope
        // proof. It must not be silently turned into an ordinary local by this solver.
        if resource_slots.contains(&variable.slot())
            || accesses.iter().any(|access| {
                access.stored.is_some_and(|value| {
                    matches!(ssa.value(value).def(), Definition::Caught { .. })
                })
            })
        {
            continue;
        }
        let writes: Vec<_> = accesses
            .iter()
            .filter(|access| access.written.is_some())
            .collect();
        if writes.is_empty() {
            continue;
        }
        if !writes.iter().any(|access| {
            matches!(
                ssa.value(access.stored.or(access.written).unwrap()).ty(),
                Value::Ref(_) | Value::Null
            )
        }) {
            continue;
        }
        let mut domain = constraints
            .domains
            .get(&variable.slot())
            .cloned()
            .unwrap_or_default();
        if variable.slot() < parameters {
            domain = match parameter_types.get(&variable.slot()) {
                Some(Type::Reference(name)) => BTreeSet::from([name.clone()]),
                _ => BTreeSet::new(),
            };
        }
        first_store.insert(
            *variable,
            writes.iter().map(|access| access.bci).min().unwrap(),
        );
        for access in writes {
            let value = access.stored.or(access.written).unwrap();
            let Some(types) = constraints.bounds.types_of(value) else {
                domain.clear();
                continue;
            };
            let types: Vec<_> = types.collect();
            let mut retained = BTreeSet::new();
            for candidate in domain {
                poll(budget, Some(access.bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    types.len() as u64 + 1,
                    Some(access.bci),
                )?;
                if types.iter().all(|source| {
                    assignable(source, &candidate, access.bci)
                        || missing_relations(source, &candidate)
                }) {
                    retained.insert(candidate);
                }
            }
            domain = retained;
            for (slot, load, projection) in constraints
                .bounds
                .local_sources(value, budget)
                .map_err(|error| crate::stop::stop_from_error(budget, error, Some(access.bci)))?
            {
                if let Some(source) = reuse.variable_at(slot, load) {
                    copies.push((source, projection, *variable, access.bci));
                }
            }
        }
        for access in accesses.iter().filter(|access| access.read.is_some()) {
            for (_, _, projection) in constraints
                .array_uses
                .range((variable.slot(), access.bci, 0)..=(variable.slot(), access.bci, u8::MAX))
            {
                let mut retained = BTreeSet::new();
                for candidate in domain {
                    poll(budget, Some(access.bci))?;
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(access.bci),
                    )?;
                    let mut component = candidate.as_str();
                    for _ in 0..*projection {
                        component = component.strip_suffix("[]").unwrap_or("");
                    }
                    if component.ends_with("[]") {
                        retained.insert(candidate);
                    }
                }
                domain = retained;
            }
            if let Some(targets) = constraints.requirements.get(&(variable.slot(), access.bci)) {
                let mut retained = BTreeSet::new();
                for candidate in domain {
                    poll(budget, Some(access.bci))?;
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        targets.len() as u64 + 1,
                        Some(access.bci),
                    )?;
                    if targets.iter().all(|target| {
                        assignable(&candidate, target, access.bci)
                            || missing_relations(&candidate, target)
                    }) {
                        retained.insert(candidate);
                    }
                }
                domain = retained;
            }
        }
        domains.insert(*variable, domain);
    }
    // Read-only parameters have a fixed descriptor type even though they have no Store.
    for (source, _, _, _) in &copies {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        if !domains.contains_key(source) {
            let fixed = if source.slot() == 0 && receiver_domain.len() == 1 {
                receiver_domain
                    .iter()
                    .next()
                    .map(|name| Type::Reference(name.clone()))
            } else if source.slot() < parameters {
                parameter_types.get(&source.slot()).cloned()
            } else if let Some(Decided::Type(ty)) = decided.get(source) {
                Some(ty.clone())
            } else {
                None
            };
            if let Some(Type::Reference(name)) = fixed {
                domains.insert(*source, BTreeSet::from([name]));
            }
        }
    }
    let fits = |source: &str, projection: u8, target: &str, at: u32| {
        let mut component = source;
        for _ in 0..projection {
            let Some(inner) = component.strip_suffix("[]") else {
                return false;
            };
            component = inner;
        }
        assignable(component, target, at)
    };
    let mut readers = BTreeMap::<LocalVariable, BTreeSet<usize>>::new();
    for (index, (source, _, target, _)) in copies.iter().enumerate() {
        charge(budget, CountedBudgetDimension::IrEdges, 2, None)?;
        readers.entry(*source).or_default().insert(index);
        readers.entry(*target).or_default().insert(index);
    }
    let mut queue: VecDeque<_> = domains.keys().copied().collect();
    let mut queued: BTreeSet<_> = domains.keys().copied().collect();
    while let Some(variable) = queue.pop_front() {
        queued.remove(&variable);
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        for index in readers.get(&variable).into_iter().flatten() {
            let (source, projection, target, at) = copies[*index];
            let source_domain = domains.get(&source).cloned().unwrap_or_default();
            let target_domain = domains.get(&target).cloned().unwrap_or_default();
            let mut source_kept = BTreeSet::new();
            let mut target_kept = BTreeSet::new();
            for from in &source_domain {
                for to in &target_domain {
                    poll(budget, Some(at))?;
                    charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
                    if fits(from, projection, to, at) {
                        source_kept.insert(from.clone());
                        target_kept.insert(to.clone());
                    }
                }
            }
            if source_domain.is_empty() {
                target_kept = target_domain.clone();
            }
            if target_domain.is_empty() {
                source_kept = source_domain.clone();
            }
            for (variable, old, kept) in [
                (source, source_domain, source_kept),
                (target, target_domain, target_kept),
            ] {
                if old != kept {
                    domains.insert(variable, kept);
                    if queued.insert(variable) {
                        queue.push_back(variable);
                    }
                }
            }
        }
    }
    let mut selected = BTreeMap::new();
    for (variable, domain) in &domains {
        let Some(at) = first_store.get(variable).copied() else {
            continue;
        };
        // Feasibility is proof, not absence: a candidate can stand as the declaration only
        // where every write provably flows into it. A Missing pair excuses a candidate from
        // being vetoed by the retention above, but absence is not evidence, so an excused
        // candidate can neither win the choice nor displace a proved-feasible one.
        let mut feasible = BTreeMap::<&String, bool>::new();
        for candidate in domain {
            let mut proved = true;
            for access in uses.get(variable).into_iter().flatten() {
                if access.written.is_none() {
                    continue;
                }
                poll(budget, Some(access.bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(access.bci),
                )?;
                let value = access.stored.or(access.written).unwrap();
                proved &= constraints
                    .bounds
                    .types_of(value)
                    .is_some_and(|mut types| types.all(|ty| assignable(ty, candidate, access.bci)));
            }
            feasible.insert(candidate, proved);
        }
        let mut minima = Vec::new();
        for candidate in domain {
            poll(budget, Some(at))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                domain.len() as u64 + 1,
                Some(at),
            )?;
            // A candidate survives as the declaration only if it is assignable to every other
            // candidate — the most specific of the set. An unproved `candidate → other` pair
            // excuses the candidate only while it is a widening with no facts: when the reverse
            // edge is proved (`other` widens to `candidate`), `candidate → other` is a narrowing,
            // which no conversion evidence ever states, so the candidate loses to the more
            // specific `other` instead of deadlocking the choice — but only where that `other`
            // is itself proved feasible. An `other` whose own writes flow in only through Missing
            // exemptions states no conversion either, so the narrowing it claims rests on the
            // same absence. (`Other$Tagged extends Other$Box` in the same jar: the bounds hold
            // {Box, Tagged}; the unproved Box → Tagged pair must not keep Box alive beside the
            // proved-widening, write-feasible Tagged. Two branches writing unrelated `First`/
            // `Second` values under one proved `Answer` descriptor keep `Answer` alive: neither
            // `First` nor `Second` is proved feasible, so neither displaces it.)
            if domain.iter().all(|other| {
                assignable(candidate, other, at)
                    || (missing_relations(candidate, other)
                        && (!assignable(other, candidate, at) || !feasible[other]))
            }) {
                minima.push(candidate);
            }
        }
        // Among the most specific survivors, a candidate whose feasibility is proved outranks
        // one whose retention rested on Missing exemptions; with no proved-feasible survivor
        // the survivors stand as they are, and a divided set still refuses to fabricate a
        // declaration.
        let mut choice: Vec<&String> = minima
            .iter()
            .filter(|candidate| feasible[*candidate])
            .copied()
            .collect();
        // A parameter has no inferred declaration to defer to a later use: the signature
        // fixes its only candidate. Missing hierarchy facts cannot authorize a physical write
        // into that type, even when it is the sole surviving candidate.
        if choice.is_empty() && variable.slot() >= parameters {
            choice.extend(minima.iter());
        }
        if let [name] = choice.as_slice() {
            selected.insert(*variable, (*name).clone());
        }
    }
    // Verify the selected declaration pair, rather than assuming arc consistency chose one.
    let mut conflicts = BTreeSet::new();
    for (source, projection, target, at) in &copies {
        poll(budget, Some(*at))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(*at))?;
        let from = selected.get(source).or_else(|| {
            if source.slot() == 0 && receiver_domain.len() == 1 {
                receiver_domain.iter().next()
            } else if source.slot() < parameters {
                parameter_types.get(&source.slot()).and_then(|ty| {
                    if let Type::Reference(name) = ty {
                        Some(name)
                    } else {
                        None
                    }
                })
            } else {
                None
            }
        });
        let proved = from
            .zip(selected.get(target))
            .is_some_and(|(from, to)| fits(from, *projection, to, *at));
        if !proved && from.is_some() {
            conflicts.insert(*target);
        }
    }
    for variable in first_store.keys() {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        let decision = if !conflicts.contains(variable)
            && let Some(name) = selected.remove(variable)
        {
            Decided::Type(Type::Reference(name))
        } else {
            let mut relations = Vec::new();
            for access in uses.get(variable).into_iter().flatten() {
                poll(budget, Some(access.bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(access.bci),
                )?;
                for outcome in relation_outcomes.get(&access.bci).into_iter().flatten() {
                    if !relations.contains(outcome) {
                        relations.push(*outcome);
                    }
                }
            }
            Decided::Unknown(NoType::ReferenceConstraints { relations })
        };
        decided.insert(*variable, decision);
    }
    Ok(())
}

/// Widen one ordinary first-write reference only when every write is reference-safe and every
/// actual local read has exactly one direct `return Object` consumer. The same-slot enumeration
/// is checked against `SlotUse` as a multiset because that earlier index omits cleanup instructions
/// and accesses whose reuse identity is unresolved.
pub(crate) type PhysicalObjectWriteCache = Option<BTreeMap<u16, Vec<(u32, Option<LocalVariable>)>>>;

#[allow(clippy::too_many_arguments)]
pub(crate) fn local_reference_write_compatibility(
    variable: LocalVariable,
    first: &FirstWrite,
    selected: &Type,
    accesses: &[SlotUse],
    resource_slots: &BTreeSet<u16>,
    has_exception_handlers: bool,
    parameters: u16,
    physical_object_write_cache: &mut PhysicalObjectWriteCache,
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    return_type: Option<&Type>,
    budget: &mut Budget,
) -> Result<Option<Decided>, StopReason> {
    let Type::Reference(first_name) = selected else {
        return Ok(None);
    };
    if first_name == "java.lang.Object"
        || first_name.ends_with("[]")
        || !matches!(ssa.value(first.stored).ty(), Value::Ref(_))
        || variable.slot() < parameters
        || resource_slots.contains(&variable.slot())
    {
        return Ok(None);
    }

    let rejected = |later| {
        Decided::Unknown(NoType::ConflictingWrites {
            first: first.at,
            later,
            declared: (*selected).clone(),
            observed: Type::Reference("java.lang.Object".to_owned()),
        })
    };

    if physical_object_write_cache.is_none() {
        let mut object_writes = BTreeMap::new();
        for block in ssa.blocks() {
            for instruction in block.instructions() {
                poll(budget, Some(instruction.bci()))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(instruction.bci()),
                )?;
                for (slot, _) in instruction.writes() {
                    poll(budget, Some(instruction.bci()))?;
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(instruction.bci()),
                    )?;
                    let Slot::Local(slot) = slot else {
                        continue;
                    };
                    if matches!(operations.get(instruction.bci()), Some(Operation::Store { slot: store_slot }) if store_slot == slot)
                        && matches!(instruction.reads(), [(Slot::Stack(_), _)])
                        && matches!(instruction.writes(), [(Slot::Local(local_slot), _)] if local_slot == slot)
                        && let Some(stored) = store_operand(operations, instruction)
                        && direct_reference_write_type(stored, ssa, operations)
                            == Some(Type::Reference("java.lang.Object".to_owned()))
                    {
                        object_writes.entry(*slot).or_insert_with(Vec::new).push((
                            instruction.bci(),
                            reuse.variable_at(*slot, instruction.bci()),
                        ));
                    }
                }
            }
        }
        *physical_object_write_cache = Some(object_writes);
    }
    let mut later = None;
    let mut ambiguous_object_write = false;
    for (bci, owner) in physical_object_write_cache
        .as_ref()
        .and_then(|writes| writes.get(&variable.slot()))
        .into_iter()
        .flatten()
    {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(*bci))?;
        if *bci <= first.at {
            continue;
        }
        match owner {
            Some(owner) if *owner == variable => {
                later = Some(later.map_or(*bci, |previous: u32| previous.min(*bci)));
            }
            Some(_) => {}
            None => {
                ambiguous_object_write = true;
                later = Some(later.map_or(*bci, |previous: u32| previous.min(*bci)));
            }
        }
    }
    let Some(later) = later else {
        return Ok(None);
    };
    let mut expected = Vec::new();
    let mut read_count = 0usize;
    let mut write_count = 0usize;
    let mut invalid_write = false;
    for access in accesses {
        poll(budget, Some(access.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(access.bci),
        )?;
        if access.path.is_none() {
            invalid_write = true;
        }
        if let Some(read) = access.read {
            expected.push((access.bci, Some(read), None, None));
            read_count += 1;
        }
        if let Some(written) = access.written {
            let stored = access.stored.unwrap_or(written);
            if !matches!(ssa.value(written).ty(), Value::Ref(_) | Value::Null)
                || !matches!(ssa.value(stored).ty(), Value::Ref(_) | Value::Null)
                || matches!(ssa.value(written).def(), Definition::Caught { .. })
                || matches!(ssa.value(stored).def(), Definition::Caught { .. })
            {
                invalid_write = true;
            }
            expected.push((access.bci, None, Some(written), access.stored));
            write_count += 1;
        }
    }
    if ambiguous_object_write
        || invalid_write
        || has_exception_handlers
        || write_count < 2
        || read_count == 0
        || !matches!(return_type, Some(Type::Reference(name)) if name == "java.lang.Object")
    {
        return Ok(Some(rejected(later)));
    }

    // Enumerate the physical slot directly. Missing reuse attribution is ambiguous, while an
    // access attributed to another lifetime is outside this LocalVariable. Keep duplicate records.
    let mut actual = Vec::new();
    let mut instructions_by_bci = BTreeMap::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            poll(budget, Some(instruction.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(instruction.bci()),
            )?;
            if instructions_by_bci
                .insert(instruction.bci(), (block.block().clone(), instruction))
                .is_some()
            {
                return Ok(Some(rejected(later)));
            }
            for (slot, value) in instruction.reads() {
                poll(budget, Some(instruction.bci()))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(instruction.bci()),
                )?;
                if *slot != Slot::Local(variable.slot()) {
                    continue;
                }
                match reuse.variable_at(variable.slot(), instruction.bci()) {
                    Some(owner) if owner == variable => {
                        actual.push((instruction.bci(), Some(*value), None, None))
                    }
                    Some(_) => {}
                    None => return Ok(Some(rejected(later))),
                }
            }
            for (slot, value) in instruction.writes() {
                poll(budget, Some(instruction.bci()))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(instruction.bci()),
                )?;
                if *slot != Slot::Local(variable.slot()) {
                    continue;
                }
                match reuse.variable_at(variable.slot(), instruction.bci()) {
                    Some(owner) if owner == variable => actual.push((
                        instruction.bci(),
                        None,
                        Some(*value),
                        store_operand(operations, instruction),
                    )),
                    Some(_) => {}
                    None => return Ok(Some(rejected(later))),
                }
            }
        }
    }
    expected.sort_unstable();
    actual.sort_unstable();
    if actual != expected {
        return Ok(Some(rejected(later)));
    }
    for access in accesses {
        poll(budget, Some(access.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(access.bci),
        )?;
        let Some(written) = access.written else {
            continue;
        };
        let stored = access.stored.unwrap_or(written);
        let direct_type = direct_reference_write_type(stored, ssa, operations);
        let named_array = matches!(ssa.value(stored).ty(), Value::Ref(RefType::Named { name, .. }) if array_descriptor(name).is_some());
        if named_array
            || matches!(direct_type, Some(Type::Reference(ref name)) if name.ends_with("[]"))
        {
            return Ok(Some(rejected(later)));
        }
    }

    let mut proved_reads = 0usize;
    for access in accesses {
        poll(budget, Some(access.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(access.bci),
        )?;
        let Some(read_value) = access.read else {
            continue;
        };
        if reuse.variable_at(variable.slot(), access.bci) != Some(variable)
            || !matches!(operations.get(access.bci), Some(Operation::Load { slot }) if *slot == variable.slot())
        {
            return Ok(Some(rejected(later)));
        }
        let Some((load_block, load)) = instructions_by_bci.get(&access.bci) else {
            return Ok(Some(rejected(later)));
        };
        if !matches!(load.reads(), [(Slot::Local(slot), value)] if *slot == variable.slot() && *value == read_value)
            || !matches!(load.writes(), [(Slot::Stack(_), _)])
        {
            return Ok(Some(rejected(later)));
        }
        let [(Slot::Stack(_), loaded)] = load.writes() else {
            return Ok(Some(rejected(later)));
        };
        if ssa.value(*loaded).replaced_by().is_some()
            || !matches!(ssa.value(*loaded).def(), Definition::Instruction { block, bci } if block == load_block && *bci == access.bci)
        {
            return Ok(Some(rejected(later)));
        }
        let [consumer] = ssa.value(*loaded).uses() else {
            return Ok(Some(rejected(later)));
        };
        let Some(consumer_bci) = consumer.bci() else {
            return Ok(Some(rejected(later)));
        };
        poll(budget, Some(consumer_bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(consumer_bci),
        )?;
        let Some((consumer_block, consumer_instruction)) = instructions_by_bci.get(&consumer_bci)
        else {
            return Ok(Some(rejected(later)));
        };
        if consumer_block != consumer.block()
            || !matches!(operations.get(consumer_bci), Some(Operation::Return))
            || !matches!(consumer_instruction.reads(), [(Slot::Stack(_), value)] if *value == *loaded)
            || !consumer_instruction.writes().is_empty()
        {
            return Ok(Some(rejected(later)));
        }
        proved_reads += 1;
    }
    if proved_reads == read_count {
        Ok(Some(Decided::Type(Type::Reference(
            "java.lang.Object".to_owned(),
        ))))
    } else {
        Ok(Some(rejected(later)))
    }
}

/// Whether the actual SSA operand of a local write is directly stated as Java `char`.
///
/// This is deliberately one producer step: descriptors on an invocation/field, the explicit
/// `i2c` opcode, or a load whose local read is the method-entry value of a char parameter. A
/// frame's shared `Int` category and a consumer's required argument type are not evidence.
pub(crate) fn local_value_has_char_source(
    value: ValueId,
    ssa: &SsaTable,
    operations: &Operations,
    parameter_types: &BTreeMap<u16, Type>,
    parameters: u16,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Definition::Instruction {
        block: definition_block,
        bci,
    } = ssa.value(value).def()
    else {
        return Ok(false);
    };
    let is_char = match operations.get(*bci) {
        Some(Operation::PrimitiveConversion {
            target: Type::Char, ..
        }) => true,
        Some(Operation::Invoke(target)) => {
            return_type_bytes(&target.raw_descriptor().0) == Some(Type::Char)
        }
        Some(Operation::Field {
            access: FieldAccess::Read,
            descriptor,
            ..
        }) => descriptor.0.as_slice() == b"C",
        Some(Operation::Load { slot }) if *slot < parameters => {
            if parameter_types.get(slot) != Some(&Type::Char) {
                false
            } else {
                let Some(block) = ssa.block(definition_block) else {
                    return Ok(false);
                };
                let mut is_entry_load = false;
                for instruction in block.instructions() {
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(instruction.bci()),
                    )?;
                    poll(budget, Some(instruction.bci()))?;
                    if instruction.bci() != *bci {
                        continue;
                    }
                    for (read_slot, read_value) in instruction.reads() {
                        charge(
                            budget,
                            CountedBudgetDimension::AnalysisSteps,
                            1,
                            Some(instruction.bci()),
                        )?;
                        poll(budget, Some(instruction.bci()))?;
                        if read_slot == &Slot::Local(*slot)
                            && matches!(
                                ssa.value(*read_value).def(),
                                Definition::Entry {
                                    slot: Slot::Local(entry_slot),
                                    ..
                                } if entry_slot == slot
                            )
                        {
                            is_entry_load = true;
                            break;
                        }
                    }
                    break;
                }
                is_entry_load
            }
        }
        _ => false,
    };
    Ok(is_char)
}

/// A literal can initialize or assign a `char` only through Java's constant-assignment range.
pub(crate) fn local_value_is_char_literal(
    value: ValueId,
    ssa: &SsaTable,
    operations: &Operations,
) -> bool {
    let Definition::Instruction { bci, .. } = ssa.value(value).def() else {
        return false;
    };
    matches!(
        operations.get(*bci),
        Some(Operation::Push(ConstantValue::Int(value))) if (0..=u16::MAX as i64).contains(value)
    )
}

/// One non-null local write's exact type, only when its stored SSA value comes directly from a
/// producer that states a reference type. This boundary deliberately does not follow Load/Store,
/// Duplicate, Phi, or an arbitrary unknown-reference chain.
pub(crate) fn direct_reference_write_type(
    value: ValueId,
    ssa: &SsaTable,
    operations: &Operations,
) -> Option<Type> {
    let Definition::Instruction { bci, .. } = ssa.value(value).def() else {
        return None;
    };
    match operations.get(*bci)? {
        Operation::Push(ConstantValue::String(_)) => {
            Some(Type::Reference("java.lang.String".to_owned()))
        }
        Operation::Push(ConstantValue::Class { .. }) => {
            Some(Type::Reference("java.lang.Class".to_owned()))
        }
        Operation::Invoke(target) => {
            let result = return_type_bytes(&target.raw_descriptor().0);
            match result {
                Some(ty @ Type::Reference(_)) => Some(ty),
                None if target.kind() == InvokeKind::Special
                    && target.name() == "<init>"
                    && target.raw_descriptor().0.ends_with(b")V")
                    && matches!(
                        ssa.value(value).ty(),
                        Value::Ref(RefType::Named { name, .. })
                            if name.as_slice() == target.raw_owner().0.as_slice()
                    ) =>
                {
                    // Frame verification permits exactly this call to convert an uninitialized
                    // allocation token. SSA records the converted aliases as definitions at this
                    // BCI, typed with the allocated class; requiring that name to equal the
                    // constructor owner excludes an unrelated/incorrectly named receiver.
                    spell_reference(target.owner()).map(Type::Reference)
                }
                _ => None,
            }
        }
        Operation::InvokeDynamic(site) => return_type_bytes(&site.raw_descriptor().0)
            .filter(|ty| matches!(ty, Type::Reference(_))),
        Operation::Field {
            access: FieldAccess::Read,
            descriptor,
            ..
        } => descriptor_type_bytes(&descriptor.0).filter(|ty| matches!(ty, Type::Reference(_))),
        Operation::Allocate { ty } => crate::names::source_class_name(ty).map(Type::Reference),
        Operation::NewArray {
            element,
            total_dimensions,
            ..
        } => array_spelling(element, u32::from(*total_dimensions)),
        _ => None,
    }
}

/// The only fallback that refines an actual null first write: every non-null stored operand must
/// independently state the same exact reference type, and at least one such write must exist.
pub(crate) fn null_leading_reference_type(
    first: &FirstWrite,
    uses: &[SlotUse],
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<Option<Type>, StopReason> {
    if !matches!(ssa.value(first.stored).ty(), Value::Null) {
        return Ok(None);
    }
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(uses.len()).unwrap_or(u64::MAX),
        Some(first.at),
    )?;
    let mut common = None;
    let mut has_non_null = false;
    for use_ in uses {
        poll(budget, Some(use_.bci))?;
        if use_.path.is_none() {
            return Ok(None);
        }
        let Some(written) = use_.written else {
            continue;
        };
        let stored = use_.stored.unwrap_or(written);
        if matches!(ssa.value(stored).ty(), Value::Null) {
            continue;
        }
        let Some(ty @ Type::Reference(_)) = direct_reference_write_type(stored, ssa, operations)
        else {
            return Ok(None);
        };
        has_non_null = true;
        if common.as_ref().is_some_and(|previous| previous != &ty) {
            return Ok(None);
        }
        common = Some(ty);
    }
    Ok(has_non_null.then_some(common).flatten())
}

/// The literal-only case reuses the declaration census, but must close each actually-read local
/// Phi against the exact direct store results before judging that candidate's reads. This slice
/// refuses loop-carried, nested, unknown and otherwise indirect Phi inputs.
pub(crate) fn literal_boolean_local_inputs_closed(
    candidate: LocalVariable,
    accesses: &[SlotUse],
    ssa: &SsaTable,
    reuse: &reuse::Plan,
    parameters: u16,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let slot = candidate.slot();
    if slot < parameters || accesses.is_empty() {
        return Ok(false);
    }

    let mut writes = BTreeSet::new();
    let mut reads = BTreeSet::new();
    let mut listed_reads = Vec::new();
    let mut listed_writes = Vec::new();
    for access in accesses {
        poll(budget, Some(access.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(access.bci),
        )?;
        if access.path.is_none() || reuse.variable_at(slot, access.bci) != Some(candidate) {
            return Ok(false);
        }
        match (access.read, access.written) {
            (Some(read), None) => {
                reads.insert(read);
                listed_reads.push((access.bci, read));
            }
            (None, Some(written)) if ssa.value(written).replaced_by().is_none() => {
                writes.insert(written);
                listed_writes.push((access.bci, written));
            }
            _ => return Ok(false),
        }
    }
    if writes.is_empty() || reads.is_empty() {
        return Ok(false);
    }

    // `slot_uses` intentionally omits elided cleanup and accesses without a reuse owner. Recheck
    // this candidate against the full physical local-access stream before treating that summary as
    // closed. A different known owner is a separate lifetime; an ownerless access at this slot is
    // ambiguous and refuses the candidate.
    let mut physical_reads = Vec::new();
    let mut physical_writes = Vec::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            let bci = instruction.bci();
            poll(budget, Some(bci))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
            for (physical_slot, value) in instruction.reads() {
                if *physical_slot != Slot::Local(slot) {
                    continue;
                }
                poll(budget, Some(bci))?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                match reuse.variable_at(slot, bci) {
                    Some(owner) if owner == candidate => physical_reads.push((bci, *value)),
                    Some(_) => {}
                    None => return Ok(false),
                }
            }
            for (physical_slot, value) in instruction.writes() {
                if *physical_slot != Slot::Local(slot) {
                    continue;
                }
                poll(budget, Some(bci))?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                match reuse.variable_at(slot, bci) {
                    Some(owner) if owner == candidate => physical_writes.push((bci, *value)),
                    Some(_) => {}
                    None => return Ok(false),
                }
            }
        }
    }
    listed_reads.sort_unstable();
    listed_writes.sort_unstable();
    physical_reads.sort_unstable();
    physical_writes.sort_unstable();
    if listed_reads != physical_reads || listed_writes != physical_writes {
        return Ok(false);
    }

    // Only a read value not already proved as a direct store result needs Phi lookup. Resolve its
    // exact definition to one block/slot and look up only that entry; unused loop Phis are never
    // admitted into a graph or followed.
    for read in reads.iter().filter(|read| !writes.contains(read)) {
        let (read_block, read_slot) = match ssa.value(*read).def() {
            Definition::Phi {
                block,
                slot: Slot::Local(phi_slot),
            } if *phi_slot == slot => (block, Slot::Local(*phi_slot)),
            _ => return Ok(false),
        };
        let mut matching_phi = None;
        for phi in ssa.phis() {
            let at = phi.block().bci();
            poll(budget, Some(at))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
            if phi.block() == read_block && phi.slot() == read_slot {
                if phi.value() != *read {
                    return Ok(false);
                }
                matching_phi = Some(phi);
                break;
            }
        }
        let Some(phi) = matching_phi else {
            return Ok(false);
        };
        let at = phi.block().bci();
        if ssa.value(*read).replaced_by().is_some()
            || reuse.variable_at(slot, at) != Some(candidate)
        {
            return Ok(false);
        }
        let mut has_direct_store_input = false;
        for input in phi.inputs() {
            poll(budget, Some(at))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
            match input {
                PhiInput::Value(value) if writes.contains(value) => {
                    has_direct_store_input = true;
                }
                // This slice proves only a directly-read Phi of literal stores. Loop-carried,
                // nested, unknown and otherwise ungrounded inputs need a separate proof.
                _ => return Ok(false),
            }
        }
        if !has_direct_store_input {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether one local variable is a `boolean` **accumulate counter**
/// (`recover-boolean-int-bitwise-operands`) and the narrower literal-only flag case.
///
/// `boolean r = false; for (boolean x : f) r ^= x; return r;` lowers `r` to an `int` local: the
/// initialising write stores `iconst_0`, the loop's write stores `iload r; iload x; ixor`, and the
/// method's own `Z` return reads the counter. The frames state one `int` shape for the four
/// int-sized primitives, so no frame states the type — but the counter's whole value graph does:
///
/// * **every write** stores a `0`/`1` value: either the literal a `boolean` is initialised with, or
///   the value of a bitwise operator whose operands are boolean evidence — the production chain
///   stays in the boolean context the applicable rule states;
/// * **every read** is consumed where a `boolean` is read: for the bitwise rule, an operand whose
///   other operand is boolean evidence, the `ireturn` of a `Z` method, or a store into a variable
///   this decision already states `boolean`; for the literal-only rule, only its exact typed sinks,
///   local boolean stores and bitwise positions are admitted;
/// * the established bitwise rule still requires at least one seeded accumulation. The separate
///   literal-only rule instead requires a complete physical-access census, any actually-read local
///   Phi to merge only direct literal store results, and an independent descriptor sink (`return Z`
///   or exact `append(Z)`).
///
/// The bitwise candidate itself reads as a `boolean` while its own writes are judged — the value it
/// carries is what its own update combines — and every other variable reads from the decision so
/// far. The literal-only candidate has no such self-seed: its stores are direct constants, its one
/// directly-read Phi (if any) merges those stores, and a read reaches an independent descriptor sink.
/// This keeps an `int` counter with an integer sibling, arithmetic read, non-zero comparison or
/// `int` store outside both proofs.
///
#[allow(clippy::too_many_arguments)]
pub(crate) fn accumulates_boolean(
    candidate: LocalVariable,
    accesses: &[SlotUse],
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    parameter_types: &BTreeMap<u16, Type>,
    fields: &field::Plan,
    return_type: Option<&Type>,
    parameters: u16,
    resource_slots: &BTreeSet<u16>,
    has_exception_handlers: bool,
    boolean_variables: &BTreeSet<LocalVariable>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    // A parameter's type is the signature's: a body's writes cannot widen it, and the counter the
    // change reads back is a local the body declares.
    if candidate.slot() < parameters {
        return Ok(false);
    }
    let is_boolean_variable =
        |variable: LocalVariable| variable == candidate || boolean_variables.contains(&variable);
    let mut accumulated = false;
    let mut literal_only = true;
    let mut write_count = 0usize;
    for access in accesses.iter().filter(|access| access.written.is_some()) {
        write_count += 1;
        let Some(stored) = access.stored else {
            return Ok(false);
        };
        let Definition::Instruction { bci, .. } = ssa.value(stored).def() else {
            return Ok(false);
        };
        let operation = operations.get(*bci);
        // The write's own production stays in the boolean bitwise context: the `0`/`1` literal a
        // `boolean` is initialised with, or the value of a bitwise operator.
        let is_literal = matches!(operation, Some(Operation::Push(ConstantValue::Int(0 | 1))));
        literal_only &= is_literal;
        if !is_literal && !matches!(operation, Some(Operation::Bitwise { .. })) {
            return Ok(false);
        }
        let proof = {
            let is_boolean_local = |value: ValueId, at: u32| {
                read_variable(ssa, operations, reuse, value, at).is_some_and(is_boolean_variable)
            };
            let mut visit = |at| charge_bitwise_proof_node(operations, at, budget);
            let mut context = BooleanProofContext {
                ssa,
                operations,
                parameter_types,
                fields,
                is_boolean_local,
                visit: &mut visit,
            };
            boolean_proof(&mut context, stored, access.bci, 0, &mut BTreeMap::new())?
        };
        if !proof.is_boolean() {
            return Ok(false);
        }
        accumulated |= proof.has_seed();
    }
    let literal_candidate = !accumulated && literal_only && write_count > 0;
    if literal_candidate && (has_exception_handlers || resource_slots.contains(&candidate.slot())) {
        return Ok(false);
    }
    if !accumulated && !literal_candidate {
        return Ok(false);
    }
    let mut independent_boolean_sink = false;
    for access in accesses.iter().filter(|access| access.read.is_some()) {
        let Some(load) = instruction_at(ssa, access.bci) else {
            return Ok(false);
        };
        let Some(Operation::Load { slot: load_slot }) = operations.get(access.bci) else {
            return Ok(false);
        };
        let [(Slot::Stack(_), loaded)] = load.writes() else {
            return Ok(false);
        };
        if *load_slot != candidate.slot() || !matches!(load.opcode(), 0x15 | 0x1a..=0x1d) {
            return Ok(false);
        }
        if literal_candidate {
            let Some(read) = access.read else {
                return Ok(false);
            };
            if reuse.variable_at(candidate.slot(), access.bci) != Some(candidate)
                || load.reads() != [(Slot::Local(candidate.slot()), read)]
            {
                return Ok(false);
            }
        }
        let mut consumption = BooleanConsumption {
            ssa,
            operations,
            reuse,
            parameter_types,
            fields,
            return_type,
            is_boolean_variable: &is_boolean_variable,
            literal_boolean_candidate: literal_candidate,
            has_descriptor_sink: false,
            budget: Some(&mut *budget),
        };
        if !consumption.consumed(*loaded, access.bci, 0, &mut BTreeSet::new())? {
            return Ok(false);
        }
        independent_boolean_sink |= consumption.has_descriptor_sink;
    }
    if accumulated {
        return Ok(true);
    }
    if !independent_boolean_sink {
        return Ok(false);
    }
    literal_boolean_local_inputs_closed(candidate, accesses, ssa, reuse, parameters, budget)
}

/// The constructor/predicate two-exit loop has two null writes before its first typed write.
/// Its Region certificate owns the constructor, array read and both joins; the declaration
/// decision still needs the type that the first null write cannot state. Read every write's
/// producer here and admit only the **common named reference**: the constructor's written frame
/// and the array element must prove the same `T`, and the method must return that `T`. The
/// constructor's owner and descriptor are the constructed class's own facts, not a threshold,
/// and the `Object` spelling an unknown frame or a null falls back to proves nothing — which is
/// also why the array element, whose frame the pass conservatively leaves unknown, is answered
/// by the array's own declared type and never by its frame.
pub(crate) fn constructor_predicate_local_type(
    variable: &LocalVariable,
    uses: &[SlotUse],
    regions: &[Region],
    ssa: &SsaTable,
    operations: &Operations,
    return_type: Option<&Type>,
    budget: &mut Budget,
) -> Result<Option<Type>, StopReason> {
    if uses.iter().filter(|use_| use_.written.is_some()).count() != 4 {
        return Ok(None);
    }
    let mut nulls = 0;
    let mut constructor_block = None;
    let mut element_block = None;
    let mut constructor_type = None;
    let mut element_type = None;
    for use_ in uses.iter().filter(|use_| use_.written.is_some()) {
        poll(budget, Some(use_.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(use_.bci),
        )?;
        let (Some(written), Some(stored)) = (use_.written, use_.stored) else {
            return Ok(None);
        };
        let Definition::Instruction { block, bci } = ssa.value(written).def() else {
            return Ok(None);
        };
        if *bci != use_.bci
            || !matches!(operations.get(*bci), Some(Operation::Store { slot }) if *slot == variable.slot())
        {
            return Ok(None);
        }
        if matches!(ssa.value(stored).ty(), Value::Null) {
            if !matches!(ssa.value(stored).def(), Definition::Instruction { bci: push, .. }
                if matches!(operations.get(*push), Some(Operation::Push(ConstantValue::Null))))
            {
                return Ok(None);
            }
            nulls += 1;
            continue;
        }
        let Definition::Instruction { bci: producer, .. } = ssa.value(stored).def() else {
            return Ok(None);
        };
        match operations.get(*producer) {
            // `<init>` is the name the class-file format itself gives every instance
            // initialization method; the owner and descriptor stay the constructed class's own
            // facts. A written frame the pass cannot name states no common type: the
            // unknown-reference `Object` fallback is not evidence.
            Some(Operation::Invoke(target))
                if target.kind() == InvokeKind::Special
                    && target.name() == "<init>"
                    && matches!(ssa.value(written).ty(), Value::Ref(RefType::Named { .. })) =>
            {
                constructor_type = written_type(ssa, operations, written).ok().flatten();
                if constructor_block.replace(block.clone()).is_some() {
                    return Ok(None);
                }
            }
            Some(Operation::ArrayElementLoad { element: None }) => {
                let Some(element_instruction) = instruction_at(ssa, *producer) else {
                    return Ok(None);
                };
                let Some(array) = element_instruction
                    .reads()
                    .iter()
                    .find_map(|(slot, value)| (*slot == Slot::Stack(0)).then_some(*value))
                else {
                    return Ok(None);
                };
                element_type = array_element(ssa, operations, array, None);
                if element_block.replace(block.clone()).is_some() {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
    }
    let (Some(constructor_block), Some(element_block)) = (constructor_block, element_block) else {
        return Ok(None);
    };
    if nulls != 2 {
        return Ok(None);
    }
    let (Some(declared), Some(element)) = (constructor_type, element_type) else {
        return Ok(None);
    };
    if declared != element || return_type != Some(&declared) {
        return Ok(None);
    }
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(
            regions
                .iter()
                .map(|region| region.blocks().len())
                .sum::<usize>(),
        )
        .unwrap_or(u64::MAX),
        Some(constructor_block.bci()),
    )?;
    poll(budget, Some(constructor_block.bci()))?;
    let mut certified = false;
    for region in regions {
        collect_guards(region, &mut |region| {
            if let Region::Loop {
                form: LoopForm::Endless,
                tests,
                exit: Some(_),
                gateway_origins,
                ..
            } = region
            {
                let owned = region.blocks();
                certified |= tests.is_empty()
                    && gateway_origins.len() == 1
                    && owned.contains(&&constructor_block)
                    && owned.contains(&&element_block);
            }
        });
    }
    Ok(certified.then_some(declared))
}

/// The variable one value denotes a read of, when it denotes a read at all.
///
/// A `load` names the variable the slot holds at the load's own BCI; the entry state or the phi of
/// a local slot names the variable the slot holds at the use point `at`. Everything else — a value
/// another instruction produced, a stack value, a caught exception — denotes no variable, which is
/// the boundary the plan's propagation keeps: one read, one hop, and no definition chain.
pub(crate) fn read_variable(
    ssa: &SsaTable,
    operations: &Operations,
    reuse: &reuse::Plan,
    value: ValueId,
    at: u32,
) -> Option<LocalVariable> {
    let (slot, read_at) = match ssa.value(value).def() {
        Definition::Instruction { bci, .. } => match operations.get(*bci) {
            Some(Operation::Load { slot }) => (*slot, *bci),
            _ => return None,
        },
        Definition::Entry { slot, .. } | Definition::Phi { slot, .. } => match slot {
            Slot::Local(slot) => (*slot, at),
            Slot::Stack(_) => return None,
        },
        Definition::Caught { .. } => return None,
    };
    reuse.variable_at(slot, read_at)
}

/// Every slot a statement's **own header** declares.
///
/// Two headers declare a local and write no statement of the body for it: the resource of a
/// `try (T n = …)` header, and the parameter of a `catch (T n)` clause. In both cases the header
/// *is* the declaration, so hoisting a second one above the statement would declare the same name
/// twice — and a slot a clause header declares is never split, for the same reason a resource's is
/// not (P3 3.4).
pub(crate) fn resource_slots(regions: &[Region]) -> BTreeSet<u16> {
    let mut slots: BTreeSet<u16> = BTreeSet::new();
    let mut walk = |region: &Region| match region {
        Region::Guard { plan, .. } => {
            if let guard::Shape::Resources { resources, .. } = plan.shape() {
                for resource in resources {
                    slots.insert(resource.slot());
                }
            }
            // A whole-construct catch's header is a declaration too: the slot it names is never
            // split, exactly like a `try`/`catch` clause's parameter slot.
            if let Some(clause) = plan.enclosing() {
                slots.insert(clause.parameter());
            }
        }
        Region::Try { catches, .. } => {
            for clause in catches {
                slots.insert(clause.parameter());
            }
        }
        _ => {}
    };
    for region in regions {
        collect_guards(region, &mut walk);
    }
    slots
}

/// Calls one visitor on every guarded region of a tree.
pub(crate) fn collect_guards(region: &Region, visit: &mut impl FnMut(&Region)) {
    visit(region);
    match region {
        Region::Sequence { regions } => {
            for region in regions {
                collect_guards(region, visit);
            }
        }
        Region::If {
            then_arm, else_arm, ..
        } => {
            collect_guards(then_arm, visit);
            collect_guards(else_arm, visit);
        }
        Region::CompoundIf {
            then_arm, else_arm, ..
        } => {
            collect_guards(then_arm, visit);
            collect_guards(else_arm, visit);
        }
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
            for group in groups {
                collect_guards(&group.arm, visit);
            }
        }
        Region::Loop { body, .. } => {
            for region in body {
                collect_guards(region, visit);
            }
        }
        // A `try` of the exception table's own shape holds regions of any kind, a guarded statement
        // among them: its header's slot is declared where both are.
        Region::Try { body, catches, .. } => {
            collect_guards(body, visit);
            for clause in catches {
                collect_guards(clause.body(), visit);
            }
        }
        Region::Guard {
            body,
            finally_body,
            enclosing_catch,
            ..
        } => {
            if let Some(body) = body {
                collect_guards(body, visit);
            }
            if let Some(cleanup) = finally_body {
                collect_guards(cleanup, visit);
            }
            if let Some(clause) = enclosing_catch {
                collect_guards(clause.body(), visit);
            }
        }
        Region::ShortCircuitValue { tail, .. } => {
            for region in tail {
                collect_guards(region, visit);
            }
        }
        Region::TwoExitReturn { .. } | Region::SharedTailEarlyReturn { .. } => {}
        Region::Straight { .. }
        | Region::Fallback { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. } => {}
    }
}

/// Carries the exit identity of each already-proved synchronized return to value placement.
///
/// This walk reads only Guard plans produced by `guard::monitor`; it does not inspect bytecode to
/// infer monitor ownership. It is charged as a bounded region-tree walk so cancellation cannot
/// publish a partial ownership table.
pub(crate) fn guard_return_ownership(
    regions: &[Region],
    budget: &mut Budget,
) -> Result<BTreeMap<u32, GuardReturnOwnership>, StopReason> {
    let mut pending: Vec<&Region> = regions.iter().rev().collect();
    let mut ownership = BTreeMap::new();
    let mut ambiguous_returns = BTreeSet::new();
    while let Some(region) = pending.pop() {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::IrItems, 1, None)?;
        match region {
            Region::Guard {
                plan,
                body,
                finally_body,
                enclosing_catch,
                ..
            } => {
                if let guard::Shape::Monitor {
                    normal_exit_bci,
                    returns: Some(return_bci),
                    ..
                } = plan.shape()
                {
                    let record = GuardReturnOwnership {
                        normal_exit_bci: *normal_exit_bci,
                        body: plan.body(),
                    };
                    if !ambiguous_returns.contains(return_bci)
                        && ownership.insert(*return_bci, record).is_some()
                    {
                        ownership.remove(return_bci);
                        ambiguous_returns.insert(*return_bci);
                    }
                }
                if let guard::Shape::MonitorBranches {
                    then_exit_bci,
                    then_return_bci,
                    else_exit_bci,
                    else_return_bci,
                    ..
                } = plan.shape()
                {
                    for (return_bci, normal_exit_bci) in [
                        (*then_return_bci, *then_exit_bci),
                        (*else_return_bci, *else_exit_bci),
                    ] {
                        let record = GuardReturnOwnership {
                            normal_exit_bci,
                            body: plan.body(),
                        };
                        if !ambiguous_returns.contains(&return_bci)
                            && ownership.insert(return_bci, record).is_some()
                        {
                            ownership.remove(&return_bci);
                            ambiguous_returns.insert(return_bci);
                        }
                    }
                }
                if let Some(body) = body {
                    pending.push(body);
                }
                if let Some(cleanup) = finally_body {
                    pending.push(cleanup);
                }
                if let Some(clause) = enclosing_catch {
                    pending.push(clause.body());
                }
            }
            Region::Sequence { regions } | Region::Loop { body: regions, .. } => {
                pending.extend(regions.iter().rev());
            }
            Region::If {
                then_arm, else_arm, ..
            } => {
                pending.push(else_arm);
                pending.push(then_arm);
            }
            Region::CompoundIf {
                then_arm, else_arm, ..
            } => {
                pending.push(else_arm);
                pending.push(then_arm);
            }
            Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
                pending.extend(groups.iter().rev().map(|group| group.arm.as_ref()));
            }
            Region::Try { body, catches, .. } => {
                pending.extend(catches.iter().rev().map(|clause| clause.body()));
                pending.push(body);
            }
            Region::Straight { .. }
            | Region::TwoExitReturn { .. }
            | Region::SharedTailEarlyReturn { .. }
            | Region::Fallback { .. }
            | Region::LoopBreak { .. }
            | Region::LoopContinue { .. }
            | Region::SwitchBreak { .. }
            | Region::GuardedTypeSwitch { .. }
            | Region::EntrySplitLoop { .. } => {}
            Region::ShortCircuitValue { tail, .. } => pending.extend(tail),
        }
    }
    Ok(ownership)
}

/// One local access of one instruction, with the region the instruction's block stands in.
#[derive(Clone)]
pub(crate) struct SlotUse {
    /// The innermost region whose statements hold the instruction, or `None` when the region tree
    /// does not claim its block.
    pub(crate) path: Option<RegionPath>,
    pub(crate) bci: u32,
    /// The value a read sees, when this is a read. The SSA value is the frame/exception-flow fact
    /// used to prove that every path reaching a post-region read has a real local definition.
    pub(crate) read: Option<ValueId>,
    /// The value a write stores; absent for a read.
    pub(crate) written: Option<ValueId>,
    /// The value a write **reads** as the one it stores, when the two are different values: a
    /// `…; istore` writes the slot and reads the stack, and only the second is the value whose own
    /// evidence says what type the slot holds. Absent where the write reads no stack value (an
    /// `iinc`) and where the instruction produces the value it writes (an invocation the SSA
    /// already places in the slot).
    pub(crate) stored: Option<ValueId>,
}

/// The path of the innermost region every use of one slot sits in.
///
/// `None` means there is no such region this layer could write a declaration in: a use whose block
/// the region tree does not claim, or **any** use inside a region that is quoted bytecode. The second
/// case is why this is not just "the common region is not a fallback": a slot whose uses span a quoted
/// region and a structured one would have to be declared at their common ancestor — but the quoted
/// text does not name the slot at all, so a declaration written above it would declare a variable the
/// produced text never uses. Such a slot keeps the declaration it has today (inside a quote: none),
/// and that run is already `Mixed`/`Fallback`.
pub(crate) fn declaration_region(uses: &[SlotUse], paths: &RegionPaths) -> Option<RegionPath> {
    let region = common_owner(uses)?;
    for use_ in uses {
        let path = use_.path.as_ref()?;
        if paths.fallbacks.contains(path) {
            return None;
        }
    }
    (!paths.fallbacks.contains(&region)).then_some(region)
}

/// The innermost lexical owner that contains every known access, regardless of whether one of its
/// descendants is quoted. This is separate from [`declaration_region`], which only returns a place
/// where a declaration can actually be written.
pub(crate) fn common_owner(uses: &[SlotUse]) -> Option<RegionPath> {
    let mut owner: Option<RegionPath> = None;
    for use_ in uses {
        let path = use_.path.as_ref()?;
        owner = Some(match owner {
            None => path.clone(),
            Some(current) => common_prefix(&current, path),
        });
    }
    owner
}

/// Whether a local has accesses on both sides of a try/catch statement.
pub(crate) fn crosses_exception_region(uses: &[SlotUse], paths: &RegionPaths) -> bool {
    paths.tries.iter().any(|try_path| {
        let mut clauses = BTreeSet::new();
        for use_ in uses {
            let Some(path) = use_.path.as_ref() else {
                clauses.insert(None);
                continue;
            };
            if path.starts_with(try_path) {
                // A try's prefix has no child index; protected code and each handler have one.
                clauses.insert(Some(path.get(try_path.len()).copied().unwrap_or(u32::MAX)));
            } else {
                clauses.insert(None);
            }
        }
        clauses.len() > 1
    })
}

/// The value one SSA name stands for once every trivial phi between it and its definition is
/// followed. The walk is bounded by the chain's own length; the frames refuse a cycle, so no
/// longer walk can answer anything.
pub(crate) fn resolved_value(mut value: ValueId, ssa: &SsaTable) -> ValueId {
    for _ in 0..64 {
        match ssa.value(value).replaced_by() {
            Some(next) => value = next,
            None => break,
        }
    }
    value
}

/// Outcome of checking whether an unsplit non-parameter local slot is reused exclusively across
/// multiple disjoint catch clauses.
pub(crate) enum DisjointCatchSlotReuse {
    /// Fewer than two catch clauses matched, or at least one use sits outside the matched catch
    /// clauses: fall through to existing single-catch / hoisting checks.
    NotApplicable,
    /// Every access lies in pairwise non-nesting catch clauses and each clause's SSA dataflow is
    /// strictly isolated to writes inside that clause, so each catch header declares its own
    /// parameter without hoisting an enclosing local.
    Disjoint,
    /// Multiple catch clauses share the slot, but either two clauses nest (JLS §6.4 shadowing) or
    /// SSA isolation failed (cross-clause value flow or missing handler entry store).
    Refused { reason: String },
}

/// Proves whether an unsplit non-parameter local slot is reused exclusively across multiple
/// pairwise non-nesting, SSA-isolated catch clauses.
pub(crate) fn prove_disjoint_catch_slot_reuse(
    variable: LocalVariable,
    variable_uses: &[SlotUse],
    paths: &RegionPaths,
    ssa: &SsaTable,
    names: &NameTable,
    reuse: &reuse::Plan,
    budget: &mut Budget,
) -> Result<DisjointCatchSlotReuse, StopReason> {
    let slot = variable.slot();
    if variable != LocalVariable::whole(slot)
        || names.whole(slot).is_none()
        || matches!(
            reuse.evidence().get(usize::from(slot)),
            Some(crate::names::SlotEvidence::Split(vars)) if vars.len() > 1
        )
    {
        return Ok(DisjointCatchSlotReuse::NotApplicable);
    }

    let mut matched = Vec::new();
    let mut inline_guard_same_slot = Vec::new();
    for (clause_path, (catch_slot, handler)) in &paths.catch_parameters {
        poll(budget, Some(handler.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(handler.bci()),
        )?;
        if *catch_slot != slot {
            continue;
        }
        if paths.inline_guard_catches.contains(clause_path) {
            inline_guard_same_slot.push(clause_path);
            continue;
        }
        if variable_uses.iter().any(|use_| {
            use_.path
                .as_ref()
                .is_some_and(|use_path| use_path.starts_with(clause_path))
        }) {
            matched.push((clause_path, handler));
        }
    }
    if matched.len() < 2 {
        return Ok(DisjointCatchSlotReuse::NotApplicable);
    }

    // JLS §6.4 forbids nested catch clauses from reusing the same parameter name/slot, including
    // any inline guard catch sharing this slot that nests with a matched catch clause.
    for (i, (p1, _)) in matched.iter().enumerate() {
        for (p2, _) in &matched[i + 1..] {
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
            if p1.starts_with(p2) || p2.starts_with(p1) {
                return Ok(DisjointCatchSlotReuse::Refused {
                    reason: format!(
                        "local {slot} is reused by nested catch parameters at regions {p1:?} and {p2:?}, violating JLS §6.4 shadowing"
                    ),
                });
            }
        }
        for inline_path in &inline_guard_same_slot {
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
            if p1.starts_with(inline_path) || inline_path.starts_with(p1) {
                return Ok(DisjointCatchSlotReuse::Refused {
                    reason: format!(
                        "local {slot} is reused by nested inline guard catch at region {inline_path:?} and catch parameter at region {p1:?}, violating JLS §6.4 shadowing"
                    ),
                });
            }
        }
    }

    // Every use must lie inside one of the matched catch clauses; because the matched clauses are
    // pairwise non-nesting, each use belongs to a unique clause.
    let mut writes_by_clause: Vec<BTreeSet<ValueId>> = vec![BTreeSet::new(); matched.len()];
    let mut reads_by_clause: Vec<Vec<(u32, ValueId)>> = vec![Vec::new(); matched.len()];
    for use_ in variable_uses {
        poll(budget, Some(use_.bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(use_.bci),
        )?;
        let Some(use_path) = use_.path.as_ref() else {
            return Ok(DisjointCatchSlotReuse::NotApplicable);
        };
        let Some(clause_index) = matched
            .iter()
            .position(|(clause_path, _)| use_path.starts_with(clause_path))
        else {
            return Ok(DisjointCatchSlotReuse::NotApplicable);
        };
        if let Some(written) = use_.written {
            writes_by_clause[clause_index].insert(written);
        }
        if let Some(read) = use_.read {
            reads_by_clause[clause_index].push((use_.bci, read));
        }
    }

    let mut phis = BTreeMap::new();
    for phi in ssa.phis() {
        poll(budget, Some(phi.block().bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(phi.block().bci()),
        )?;
        phis.insert(phi.value(), phi.inputs());
    }

    for (clause_index, (clause_path, handler)) in matched.iter().enumerate() {
        poll(budget, Some(handler.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(ssa.blocks().len())
                .unwrap_or(u64::MAX)
                .saturating_add(1),
            Some(handler.bci()),
        )?;
        let Some(entry) = ssa.block(handler).and_then(|block| {
            block
                .instructions()
                .iter()
                .find(|instruction| instruction.bci() == handler.bci())
                .and_then(|instruction| {
                    instruction
                        .writes()
                        .iter()
                        .find_map(|(written_slot, value)| {
                            (written_slot == &Slot::Local(slot)).then_some(*value)
                        })
                })
        }) else {
            return Ok(DisjointCatchSlotReuse::Refused {
                reason: format!(
                    "local {slot} at catch region {clause_path:?} has no proved handler entry store"
                ),
            });
        };
        let writes_in_clause = &writes_by_clause[clause_index];
        if !writes_in_clause.contains(&entry) {
            return Ok(DisjointCatchSlotReuse::Refused {
                reason: format!(
                    "local {slot} at catch region {clause_path:?} does not own its handler entry store"
                ),
            });
        }
        for &(read_bci, read) in &reads_by_clause[clause_index] {
            let mut pending = vec![read];
            let mut visited = BTreeSet::new();
            while let Some(value) = pending.pop() {
                poll(budget, Some(read_bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(read_bci),
                )?;
                if !visited.insert(value) {
                    continue;
                }
                if writes_in_clause.contains(&value) {
                    continue;
                }
                let named = ssa.value(value);
                if let Some(replacement) = named.replaced_by() {
                    pending.push(replacement);
                } else if let Definition::Phi { .. } = named.def() {
                    let Some(inputs) = phis.get(&value) else {
                        return Ok(DisjointCatchSlotReuse::Refused {
                            reason: format!(
                                "local {slot} escapes catch parameter scope at region {clause_path:?}; its catch header cannot declare a method-visible local"
                            ),
                        });
                    };
                    if inputs.is_empty() {
                        return Ok(DisjointCatchSlotReuse::Refused {
                            reason: format!(
                                "local {slot} escapes catch parameter scope at region {clause_path:?}; its catch header cannot declare a method-visible local"
                            ),
                        });
                    }
                    for input in *inputs {
                        match input {
                            PhiInput::Value(next) => pending.push(*next),
                            PhiInput::Itself => {
                                return Ok(DisjointCatchSlotReuse::Refused {
                                    reason: format!(
                                        "local {slot} escapes catch parameter scope at region {clause_path:?}; its catch header cannot declare a method-visible local"
                                    ),
                                });
                            }
                        }
                    }
                } else {
                    return Ok(DisjointCatchSlotReuse::Refused {
                        reason: format!(
                            "local {slot} escapes catch parameter scope at region {clause_path:?}; its catch header cannot declare a method-visible local"
                        ),
                    });
                }
            }
        }
    }

    Ok(DisjointCatchSlotReuse::Disjoint)
}

/// A catch header owns its entry store. Reusing its slot in another clause is harmless only when
/// the SSA value written by that entry cannot reach a read outside this clause. Unknown phi inputs
/// keep the old refusal; bytecode order or a matching slot alone is not a binding proof.
pub(crate) fn catch_parameter_stays_in_clause(
    ssa: &SsaTable,
    operations: &Operations,
    uses: &[SlotUse],
    clause: &[u32],
    handler: &CanonicalBlockId,
    slot: u16,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(entry) = ssa.block(handler).and_then(|block| {
        block
            .instructions()
            .iter()
            .find(|instruction| instruction.bci() == handler.bci())
            .and_then(|instruction| {
                instruction
                    .writes()
                    .iter()
                    .find_map(|(written_slot, value)| {
                        (written_slot == &Slot::Local(slot)).then_some(*value)
                    })
            })
    }) else {
        return Ok(false);
    };
    let mut phis = BTreeMap::new();
    for phi in ssa.phis() {
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(handler.bci()),
        )?;
        phis.insert(phi.value(), phi.inputs());
    }
    let try_owner = (clause.len() > 1).then_some(&clause[..clause.len() - 1]);
    for use_ in uses {
        if let Some(path) = use_.path.as_ref() {
            if path.starts_with(clause) {
                continue;
            }
            // Per JLS §6.4, a catch parameter cannot shadow a local declared in an enclosing scope.
            // Sibling clauses inside the same `try`/`catch` (e.g. the protected `try` body) can
            // hold disjoint block-scoped declarations, whereas any use outside `try_owner` would
            // hoist the local above `try`/`catch` and must keep the catch-scope refusal.
            if try_owner.is_some_and(|owner| !path.starts_with(owner)) {
                return Ok(false);
            }
        }
        let Some(read) = use_.read else { continue };
        let mut pending = vec![read];
        let mut visited = BTreeSet::new();
        while let Some(value) = pending.pop() {
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(use_.bci),
            )?;
            if !visited.insert(value) {
                continue;
            }
            // The binding is this handler's entry store, not the shared local slot. A Caught
            // definition records a throw site and can belong to a different catch clause.
            if value == entry {
                return Ok(false);
            }
            let named = ssa.value(value);
            if let Some(replacement) = named.replaced_by() {
                pending.push(replacement);
            } else if let Definition::Phi { .. } = named.def() {
                let Some(inputs) = phis.get(&value) else {
                    return Ok(false);
                };
                if inputs.is_empty() {
                    return Ok(false);
                }
                for input in *inputs {
                    match input {
                        PhiInput::Value(value) => pending.push(*value),
                        PhiInput::Itself => return Ok(false),
                    }
                }
            } else if let Definition::Instruction { bci, .. } = named.def() {
                let Some(instruction) = instruction_at(ssa, *bci) else {
                    return Ok(false);
                };
                match operations.get(*bci) {
                    Some(Operation::Store { .. }) => {
                        let Some(stored) = store_operand(operations, instruction) else {
                            return Ok(false);
                        };
                        pending.push(stored);
                    }
                    Some(Operation::Load { .. }) => {
                        let Some((_, loaded)) = instruction
                            .reads()
                            .iter()
                            .find(|(slot, _)| matches!(slot, Slot::Local(_)))
                        else {
                            return Ok(false);
                        };
                        pending.push(*loaded);
                    }
                    // Any SSA instruction can only transmit the catch parameter if one of its
                    // explicit SSA reads transitively depends on `entry`. Walk all instruction
                    // reads instead of whitelisting a single method signature.
                    Some(Operation::Push(_)) => {}
                    Some(_) => {
                        pending.extend(instruction.reads().iter().map(|(_, value)| *value));
                    }
                    None => return Ok(false),
                }
            }
        }
    }
    Ok(true)
}

/// An `iinc` has an int-shaped JVM slot even when Java source would have to call it a boolean.
/// Hoisting a cross-catch declaration is safe only when the source type can spell the increment.
/// A decided reference type states the class the declaration spells; the write-value proof below
/// still decides whether the store the type was read from is one this builder can present, so the
/// admission alone presents nothing. The remaining numeric categories state the type their own
/// `*store`/`*load` family spells, and an `iinc` can never reach one of their slots — the same
/// answer the int case gives, read off the verifier's own table instead of assumed.
pub(crate) fn cross_exception_store_type_is_proven(
    decided: Option<&Decided>,
    has_increment: bool,
) -> bool {
    match decided {
        Some(Decided::Type(Type::Int)) => true,
        Some(Decided::Type(Type::Boolean)) => !has_increment,
        Some(Decided::Type(Type::Reference(_))) => !has_increment,
        Some(Decided::Type(Type::Long | Type::Float | Type::Double)) => !has_increment,
        _ => false,
    }
}

/// A newly admitted reference Load is safe for a cross-region declaration only when its own
/// verifier type proves assignment to that declaration. Without class hierarchy evidence this
/// accepts an exact type or any reference assigned to Object; unknown/subtype relations stay
/// refused instead of treating `Reference` as a complete compatibility proof.
#[cfg(test)]
pub(crate) fn presented_reference_load_matches_declared_type(
    value: ValueId,
    ssa: &SsaTable,
    decided: Option<&Decided>,
) -> bool {
    let Some(Decided::Type(Type::Reference(declared))) = decided else {
        return false;
    };
    if declared == "java.lang.Object" {
        return matches!(ssa.value(value).ty(), Value::Ref(_));
    }
    matches!(ssa.value(value).ty(), Value::Ref(RefType::Named { .. }))
        && matches!(value_type(ssa.value(value).ty()), Ok(Some(Type::Reference(observed))) if observed.as_str() == declared.as_str())
}

/// Proves that each local read's SSA value is made only from stores the region builder can present.
///
/// The frame pass has already merged normal and exception inputs into the SSA phis. Requiring every
/// leaf to be an instruction that writes this same `LocalVariable` uses that merge as the DA proof:
/// an entry value, caught reference, unrepresented predecessor, or loop self-edge is insufficient.
/// This intentionally rejects more shapes than the JVM could verify; it never infers assignment
/// from bytecode order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn all_reads_reach_source_writes(
    ssa: &SsaTable,
    operations: &Operations,
    uses: &[SlotUse],
    paths: &RegionPaths,
    elided_cleanup: &BTreeSet<u32>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    // Declaration placement proves assignment on the SSA paths. The actual builder owns RHS
    // syntax and evaluation order; duplicating that grammar here rejects otherwise valid stores.
    // If rendering later refuses one of these writes, the presentation checkpoint closes all
    // dependent declarations and reads rather than publishing an unassigned Java variable.
    for write in uses.iter().filter(|use_| use_.written.is_some()) {
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(write.bci),
        )?;
        let Some(written) = write.written else {
            return Ok(false);
        };
        let Definition::Instruction { block, bci } = ssa.value(written).def() else {
            return Ok(false);
        };
        let effective_path = paths
            .instruction_paths
            .get(bci)
            .or_else(|| paths.paths.get(block));
        if *bci != write.bci
            || effective_path.is_none_or(|path| {
                paths.fallbacks.contains(path) || write.path.as_ref() != Some(path)
            })
        {
            return Ok(false);
        }
        let Some(step) = instruction_at(ssa, *bci) else {
            return Ok(false);
        };
        match operations.get(*bci) {
            Some(Operation::Store { slot }) => {
                if step.writes() != [(Slot::Local(*slot), written)]
                    || write.stored != store_operand(operations, step)
                    || write.stored.is_none()
                {
                    return Ok(false);
                }
            }
            Some(Operation::Increment { slot, .. }) => {
                if write.stored.is_some()
                    || step.reads().len() != 1
                    || step.writes() != [(Slot::Local(*slot), written)]
                    || step.reads()[0].0 != Slot::Local(*slot)
                    || !uses.iter().any(|use_| {
                        use_.bci == write.bci
                            && use_.path == write.path
                            && use_.read == Some(step.reads()[0].1)
                    })
                {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    let writes: BTreeSet<u32> = uses
        .iter()
        .filter(|use_| use_.written.is_some())
        .map(|use_| use_.bci)
        .collect();
    if writes.is_empty() {
        return Ok(false);
    }
    let mut phis: BTreeMap<ValueId, &[PhiInput]> = BTreeMap::new();
    for phi in ssa.phis() {
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(phi.block().bci()),
        )?;
        phis.insert(phi.value(), phi.inputs());
    }
    let mut saw_read = false;
    for use_ in uses.iter().filter(|use_| use_.read.is_some()) {
        saw_read = true;
        let mut pending = vec![use_.read.expect("filtered local read")];
        let mut visited = BTreeSet::new();
        let mut reached_write = false;
        while let Some(value) = pending.pop() {
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(use_.bci),
            )?;
            if !visited.insert(value) {
                continue;
            }
            let named = ssa.value(value);
            if let Some(replaced) = named.replaced_by() {
                pending.push(replaced);
                continue;
            }
            match named.def() {
                Definition::Instruction { bci, .. } if writes.contains(bci) => {
                    reached_write = true;
                }
                Definition::Instruction { bci, .. } if elided_cleanup.contains(bci) => {
                    let Some(step) = instruction_at(ssa, *bci) else {
                        return Ok(false);
                    };
                    match operations.get(*bci) {
                        Some(Operation::Increment { slot, .. })
                            if step.reads().len() == 1
                                && step.reads()[0].0 == Slot::Local(*slot) =>
                        {
                            pending.push(step.reads()[0].1);
                        }
                        Some(Operation::Store { .. }) => {
                            reached_write = true;
                        }
                        _ => return Ok(false),
                    }
                }
                Definition::Phi { .. } => {
                    let Some(inputs) = phis.get(&value) else {
                        return Ok(false);
                    };
                    if inputs.is_empty() {
                        return Ok(false);
                    }
                    for input in inputs.iter() {
                        match input {
                            PhiInput::Value(value) => pending.push(*value),
                            // A backedge retaining the current value does not assign it. The
                            // other inputs must still reach a real presented definition; a
                            // cycle with no such root is rejected below.
                            PhiInput::Itself => {}
                        }
                    }
                }
                Definition::Entry { .. }
                | Definition::Instruction { .. }
                | Definition::Caught { .. } => return Ok(false),
            }
        }
        if !reached_write {
            return Ok(false);
        }
    }
    Ok(saw_read)
}

/// The array one accepted element read subscripts: one local load of the array reference, in the
/// read's own basic block, consumed by that read and nothing else.
///
/// The disciplines are the element read's own — same block, one use, a presented region — plus
/// the shared `seen` set, so the store's interval walk counts the load among the instructions
/// the one expression tree owns. A deeper array expression (a field read, a call, another element
/// read) is a later slice's question, and stays refused here.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn presented_array_operand(
    ssa: &SsaTable,
    operations: &Operations,
    paths: &RegionPaths,
    value: ValueId,
    store_block: &CanonicalBlockId,
    consumer: u32,
    seen: &mut BTreeSet<ValueId>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        1,
        Some(consumer),
    )?;
    if !seen.insert(value) {
        return Ok(false);
    }
    let Definition::Instruction { block, bci } = ssa.value(value).def() else {
        return Ok(false);
    };
    if !matches!(ssa.value(value).ty(), Value::Ref(_))
        || block != store_block
        || *bci >= consumer
        || !matches!(operations.get(*bci), Some(Operation::Load { .. }))
        || !single_use_at_with_budget(ssa, value, block, consumer, budget)?
        || paths
            .paths
            .get(block)
            .is_none_or(|path| paths.fallbacks.contains(path))
    {
        return Ok(false);
    }
    let Some(instruction) = instruction_at(ssa, *bci) else {
        return Ok(false);
    };
    let Some(Operation::Load { slot }) = operations.get(*bci) else {
        return Ok(false);
    };
    Ok(local_read(instruction, *slot).is_some())
}

#[cfg(test)]
pub(crate) fn presented_load_is_immediate_predecessor(
    instructions: &[SsaInstruction],
    producer: u32,
    consumer: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    for pair in instructions.windows(2) {
        poll(budget, Some(pair[0].bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(pair[0].bci()),
        )?;
        if pair[0].bci() == producer && pair[1].bci() == consumer {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a local reference Load copies a caught parameter, directly or through local
/// Store/Load/Phi aliases. Such a value belongs to its catch clause; using it to initialize a
/// declaration that crosses that clause can assign an unrelated exception type to the declared
/// local. Entry values remain valid here because a method parameter is already in scope.
#[cfg(test)]
pub(crate) fn presented_reference_load_is_independent_of_caught_parameter(
    ssa: &SsaTable,
    operations: &Operations,
    paths: &RegionPaths,
    load: ValueId,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Definition::Instruction { bci, .. } = ssa.value(load).def() else {
        return Ok(false);
    };
    let Some(instruction) = instruction_at(ssa, *bci) else {
        return Ok(false);
    };
    let Some((_, loaded)) = instruction
        .reads()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Local(_)))
    else {
        return Ok(false);
    };

    // Treat the Load's actual local input as an outside read for each catch binding. Reuse the
    // declaration planner's bounded SSA alias walk so Store/Load/Phi and missing-edge behavior
    // stay identical to the existing catch-escape proof.
    let source = [SlotUse {
        path: None,
        bci: *bci,
        read: Some(*loaded),
        written: None,
        stored: None,
    }];
    for (clause, (slot, handler)) in &paths.catch_parameters {
        if !catch_parameter_stays_in_clause(
            ssa, operations, &source, clause, handler, *slot, budget,
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The reference value a cross-exception store can safely present as its own declaration's
/// initializer. A same-block local Load reuses [`presented_array_operand`] for its actual local read,
/// single-use and presented-path proof, then requires the Load to immediately precede the store.
/// Loads and verified construction sites may sit outside a protected arm. A constructor still
/// requires its complete exact site/run proof; zero-argument static calls retain their protected-arm
/// requirement. Every accepted value stays in its original block and evaluation position.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn presented_reference_store_value(
    ssa: &SsaTable,
    operations: &Operations,
    sites: &init::Sites,
    paths: &RegionPaths,
    value: ValueId,
    store_block: &CanonicalBlockId,
    consumer: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        1,
        Some(consumer),
    )?;
    let Definition::Instruction {
        block: block_id,
        bci,
    } = ssa.value(value).def()
    else {
        return Ok(false);
    };
    if block_id != store_block
        || *bci >= consumer
        || !matches!(ssa.value(value).ty(), Value::Ref(_))
        || paths
            .paths
            .get(block_id)
            .is_none_or(|path| paths.fallbacks.contains(path))
    {
        return Ok(false);
    }
    let in_protected_arm = paths.tries.iter().any(|try_path| {
        paths
            .paths
            .get(block_id)
            .is_some_and(|path| path.starts_with(try_path) && path.get(try_path.len()) == Some(&0))
    });
    let Some(block) = ssa.block(block_id) else {
        return Ok(false);
    };
    match operations.get(*bci) {
        Some(Operation::Load { .. }) => {
            let mut seen = BTreeSet::new();
            if !presented_array_operand(
                ssa,
                operations,
                paths,
                value,
                store_block,
                consumer,
                &mut seen,
                budget,
            )? {
                return Ok(false);
            }
            let Some(ssa_block) = ssa.block(block_id) else {
                return Ok(false);
            };
            Ok(presented_load_is_immediate_predecessor(
                ssa_block.instructions(),
                *bci,
                consumer,
                budget,
            )? && presented_reference_load_is_independent_of_caught_parameter(
                ssa, operations, paths, value, budget,
            )?)
        }
        Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Special && target.name() == "<init>" =>
        {
            if !single_use_at_with_budget(ssa, value, block_id, consumer, budget)? {
                return Ok(false);
            }
            // The construction this value came from: the site's own verified expression is the
            // whole run from the allocation to this constructor call, and the store is the run's
            // immediate next instruction.
            let Some(site) = sites.site_producing(ssa, value) else {
                return Ok(false);
            };
            if site.expression.is_empty() || !site.expression.contains(bci) || site.head > *bci {
                return Ok(false);
            }
            let run: BTreeSet<u32> = block
                .instructions()
                .iter()
                .map(|instruction| instruction.bci())
                .filter(|at| *at >= site.head && *at < consumer)
                .collect();
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(site.head),
            )?;
            Ok(run == site.expression)
        }
        Some(Operation::Invoke(target)) if target.kind() == InvokeKind::Static => {
            if !in_protected_arm
                || !single_use_at_with_budget(ssa, value, block_id, consumer, budget)?
            {
                return Ok(false);
            }
            let run: BTreeSet<u32> = block
                .instructions()
                .iter()
                .map(|instruction| instruction.bci())
                .filter(|at| *at >= *bci && *at < consumer)
                .collect();
            Ok(run.len() == 1
                && is_java_identifier(target.name())
                && matches!(
                    return_type_bytes(&target.raw_descriptor().0),
                    Some(Type::Reference(_))
                ))
        }
        _ => Ok(false),
    }
}

/// The longest prefix two region paths share: the innermost region that contains both.
pub(crate) fn common_prefix(left: &RegionPath, right: &RegionPath) -> RegionPath {
    left.iter()
        .zip(right)
        .take_while(|(left, right)| left == right)
        .map(|(step, _)| *step)
        .collect()
}

/// The path of a region nested inside the region `path` names, at the given child index.
pub(crate) fn child(path: &[u32], index: u32) -> RegionPath {
    let mut nested = path.to_vec();
    nested.push(index);
    nested
}

/// The region held at one child index, in the same order `collect_paths` uses.
pub(crate) fn child_region_at(region: &Region, index: usize) -> Option<&Region> {
    match region {
        Region::Sequence { regions } => regions.get(index),
        Region::If {
            then_arm, else_arm, ..
        }
        | Region::CompoundIf {
            then_arm, else_arm, ..
        } => match index {
            0 => Some(then_arm),
            1 => Some(else_arm),
            _ => None,
        },
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
            groups.get(index).map(|group| group.arm.as_ref())
        }
        Region::Loop { body, .. } => body.get(index),
        Region::Try { body, catches, .. } => match index {
            0 => Some(body),
            _ => catches.get(index - 1).map(CatchClause::body),
        },
        Region::Guard {
            body,
            finally_body,
            enclosing_catch,
            ..
        } => match index {
            0 => body.as_deref(),
            1 => finally_body.as_deref(),
            2 => enclosing_catch.as_deref().map(CatchClause::body),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `path` descends through the protected-body child of exactly one named catch
/// (single-type or multi-catch, optionally enclosed as child `0` of a `Region::Guard` wrapping
/// that `Region::Try`) whose handler entry physically stores the caught value into `slot`.
///
#[derive(Clone, Copy)]
pub(crate) struct CatchSlotLookup<'a> {
    pub(crate) operations: &'a Operations,
    pub(crate) instructions: &'a BTreeMap<u32, &'a SsaInstruction>,
    pub(crate) ssa: &'a SsaTable,
}

/// This is the narrow declaration-plan exception for an initialized local/iterator row that shares
/// a local slot reserved by its own try's catch header. The region tree supplies the typed handler
/// association; the method's operations and SSA supply the exact `astore` fact. A catch in a
/// sibling try, a catch-all, a non-try guard, a different slot, or a path through a catch body
/// does not certify the ordinary protected-body declaration.
pub(crate) fn named_catch_slot_for_protected_path(
    regions: &[Region],
    path: &[u32],
    slot: u16,
    lookup: CatchSlotLookup<'_>,
    budget: &mut Budget,
    at: u32,
) -> Result<bool, StopReason> {
    let CatchSlotLookup {
        operations,
        instructions,
        ssa,
    } = lookup;
    let Some((&root_index, remaining)) = path.split_first() else {
        return Ok(false);
    };
    let Some(mut region) = regions.get(usize::try_from(root_index).unwrap_or(usize::MAX)) else {
        return Ok(false);
    };
    let mut certified = false;
    let mut protected_try_seen = false;
    for depth in 0..path.len() {
        poll(budget, Some(at))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if let Region::Guard { body, .. } = region {
            let Some(&child_index) = remaining.get(depth) else {
                return Ok(false);
            };
            if child_index != 0 || !matches!(body.as_deref(), Some(Region::Try { .. })) {
                return Ok(false);
            }
        }
        let Some(&child_index) = remaining.get(depth) else {
            break;
        };
        if matches!(region, Region::Try { .. }) && child_index != 0 {
            return Ok(false);
        }
        if child_index == 0
            && let Region::Try {
                catches,
                transparent,
                ..
            } = region
        {
            if transparent.is_some() || protected_try_seen || catches.len() != 1 {
                return Ok(false);
            }
            protected_try_seen = true;
            let mut matching = 0usize;
            for clause in catches {
                let handler_bci = clause.handler().bci();
                poll(budget, Some(handler_bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    1,
                    Some(handler_bci),
                )?;
                if clause.parameter() != slot
                    || !matches!(clause.types(), crate::guard::CatchTypes::Named(types) if !types.is_empty())
                {
                    continue;
                }
                let handler_instruction = instructions.get(&handler_bci);
                if let Some(instruction) = handler_instruction {
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        u64::try_from(
                            instruction
                                .reads()
                                .len()
                                .saturating_add(instruction.writes().len()),
                        )
                        .unwrap_or(u64::MAX),
                        Some(handler_bci),
                    )?;
                }
                let caught_store = matches!(operations.get(handler_bci),
                    Some(Operation::Store { slot: stored_slot }) if *stored_slot == slot)
                    && handler_instruction.is_some_and(|instruction| {
                        matches!(instruction.opcode(), 0x3a | 0x4b..=0x4e)
                            && instruction
                                .reads()
                                .iter()
                                .filter(|(read, _)| matches!(read, Slot::Stack(_)))
                                .count()
                                == 1
                            && instruction.writes().len() == 1
                            && instruction.writes().iter().any(|(written, value)| {
                                *written == Slot::Local(slot)
                                    && matches!(ssa.value(*value).def(),
                                        Definition::Instruction { bci, .. } if *bci == handler_bci)
                            })
                    })
                    && ssa.block(clause.handler()).is_some_and(|block| {
                        block
                            .instructions()
                            .first()
                            .is_some_and(|instruction| instruction.bci() == handler_bci)
                    });
                if caught_store {
                    matching = matching.saturating_add(1);
                }
            }
            if matching == 1 {
                certified = true;
            } else {
                return Ok(false);
            }
        }
        let child_index = usize::try_from(child_index).unwrap_or(usize::MAX);
        let Some(child) = child_region_at(region, child_index) else {
            return Ok(false);
        };
        region = child;
    }
    Ok(certified)
}

/// Which region holds each block, as the path from the method body down to it.
pub(crate) struct RegionPaths {
    pub(crate) paths: BTreeMap<CanonicalBlockId, RegionPath>,
    /// A guard may split one canonical block between its protected call and normal cleanup.
    pub(crate) instruction_paths: BTreeMap<u32, RegionPath>,
    /// The paths whose region is a [`Region::Fallback`]: a quoted run, which holds no statements
    /// this layer could declare a local in.
    pub(crate) fallbacks: BTreeSet<RegionPath>,
    /// The lexical paths of exception regions, used to distinguish ordinary branch hoisting from
    /// a declaration whose value must cross a protected range or handler.
    pub(crate) tries: BTreeSet<RegionPath>,
    /// The exact Test5 guard whose pre-try resource store is proved by its SSA certificate.
    pub(crate) multi_return_guards: BTreeSet<RegionPath>,
    /// Catch parameters belong to their handler clause's block, not to the whole method. Keeping
    /// the parameter slot and clause path lets the declaration plan reject a reused identity that
    /// escapes that lexical owner.
    pub(crate) catch_parameters: BTreeMap<RegionPath, (u16, CanonicalBlockId)>,
    /// Inline guard enclosing catches share the guard's own region path rather than a dedicated
    /// child catch path, so their prefix also covers the guard's protected body.
    pub(crate) inline_guard_catches: BTreeSet<RegionPath>,
}

/// The region tree as paths, for the slots whose declaration has to be moved.
pub(crate) fn region_paths(regions: &[Region]) -> RegionPaths {
    let mut paths = RegionPaths {
        paths: BTreeMap::new(),
        instruction_paths: BTreeMap::new(),
        fallbacks: BTreeSet::new(),
        tries: BTreeSet::new(),
        multi_return_guards: BTreeSet::new(),
        catch_parameters: BTreeMap::new(),
        inline_guard_catches: BTreeSet::new(),
    };
    for (index, region) in regions.iter().enumerate() {
        collect_paths(
            region,
            &child(&[], u32::try_from(index).unwrap_or(u32::MAX)),
            &mut paths,
        );
    }
    paths
}

/// Splits per-instruction paths on a canonical block shared between a structured `finally`'s lead,
/// protected `try` body, and `finally` entry so declarations in each clause keep exact lexical paths.
fn populate_structured_finally_instruction_paths(
    regions: &[Region],
    ssa: &SsaTable,
    out: &mut RegionPaths,
) {
    fn visit(region: &Region, path: &RegionPath, ssa: &SsaTable, out: &mut RegionPaths) {
        match region {
            Region::Sequence { regions } => {
                for (index, part) in regions.iter().enumerate() {
                    visit(
                        part,
                        &child(path, u32::try_from(index).unwrap_or(u32::MAX)),
                        ssa,
                        out,
                    );
                }
            }
            Region::If {
                then_arm, else_arm, ..
            }
            | Region::CompoundIf {
                then_arm, else_arm, ..
            } => {
                visit(then_arm, &child(path, 0), ssa, out);
                visit(else_arm, &child(path, 1), ssa, out);
            }
            Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
                for (index, group) in groups.iter().enumerate() {
                    visit(
                        &group.arm,
                        &child(path, u32::try_from(index).unwrap_or(u32::MAX)),
                        ssa,
                        out,
                    );
                }
            }
            Region::Loop { body, .. } => {
                for (index, part) in body.iter().enumerate() {
                    visit(
                        part,
                        &child(path, u32::try_from(index).unwrap_or(u32::MAX)),
                        ssa,
                        out,
                    );
                }
            }
            Region::Try { body, catches, .. } => {
                visit(body, &child(path, 0), ssa, out);
                for (index, clause) in catches.iter().enumerate() {
                    visit(
                        clause.body(),
                        &child(path, u32::try_from(index + 1).unwrap_or(u32::MAX)),
                        ssa,
                        out,
                    );
                }
            }
            Region::Guard {
                plan,
                body,
                finally_body,
                enclosing_catch,
                ..
            } => {
                if let Some(sf) = plan.structured_finally()
                    && let guard::Shape::Finally { cleanup, .. } = plan.shape()
                {
                    let lead = plan.lead();
                    let body_span = plan.body();
                    if let Some(block) = ssa.block(&sf.entry) {
                        for insn in block.instructions() {
                            let bci = insn.bci();
                            if lead.0 <= bci && bci < lead.1 {
                                out.instruction_paths.insert(bci, path.clone());
                            } else if body_span.0 <= bci && bci < body_span.1 {
                                out.instruction_paths.insert(bci, child(path, 0));
                            } else if cleanup.0 <= bci && bci < cleanup.1 {
                                out.instruction_paths.insert(bci, child(path, 1));
                            }
                        }
                    }
                    if lead.0 < lead.1
                        && let Some(lead_block) = plan.owned().iter().find(|b| b.bci() == lead.0)
                        && let Some(block) = ssa.block(lead_block)
                    {
                        for insn in block.instructions() {
                            let bci = insn.bci();
                            if lead.0 <= bci && bci < lead.1 {
                                out.instruction_paths.insert(bci, path.clone());
                            }
                        }
                    }
                }
                if let Some(frag) = plan.fragmented_shared_finally()
                    && let guard::Shape::SharedFinally { normal_cleanup, .. } = plan.shape()
                {
                    let lead = plan.lead();
                    if lead.0 < lead.1
                        && let Some(lead_block) = plan.owned().iter().find(|b| b.bci() == lead.0)
                        && let Some(block) = ssa.block(lead_block)
                    {
                        for insn in block.instructions() {
                            let bci = insn.bci();
                            if lead.0 <= bci && bci < lead.1 {
                                out.instruction_paths.insert(bci, path.clone());
                            }
                        }
                    }
                    // When the rendered `finally` copy is fused onto the tail of a protected block,
                    // anchor its instructions at the `Region::Guard` path rather than the inner body.
                    if let Some(stub) = frag
                        .try_stubs
                        .iter()
                        .chain(frag.catch_stubs.iter())
                        .find(|stub| !stub.standalone && stub.cleanup_span == *normal_cleanup)
                        && let Some(block) = ssa.block(&stub.block)
                    {
                        for insn in block.instructions() {
                            let bci = insn.bci();
                            if normal_cleanup.0 <= bci && bci < normal_cleanup.1 {
                                out.instruction_paths.insert(bci, path.clone());
                            }
                        }
                    }
                }
                if let Some(body) = body {
                    visit(body, &child(path, 0), ssa, out);
                }
                if let Some(cleanup) = finally_body {
                    visit(cleanup, &child(path, 1), ssa, out);
                }
                if let Some(clause) = enclosing_catch {
                    visit(clause.body(), &child(path, 2), ssa, out);
                }
            }
            Region::ShortCircuitValue { tail, .. } => {
                for part in tail {
                    visit(part, path, ssa, out);
                }
            }
            _ => {}
        }
    }
    for (index, region) in regions.iter().enumerate() {
        visit(
            region,
            &child(&[], u32::try_from(index).unwrap_or(u32::MAX)),
            ssa,
            out,
        );
    }
}

/// Fills the path of every block one region claims, innermost region first.
///
/// A nested region is walked **before** the region that holds it, so a block both could claim
/// belongs to the inner one: a loop's header is the body's first block, and the body's statements are
/// where its statements are written while the loop's own test is written inside the loop statement.
pub(crate) fn collect_paths(region: &Region, path: &RegionPath, out: &mut RegionPaths) {
    match region {
        Region::If {
            then_arm, else_arm, ..
        } => {
            collect_paths(then_arm, &child(path, 0), out);
            collect_paths(else_arm, &child(path, 1), out);
        }
        Region::CompoundIf {
            then_arm, else_arm, ..
        } => {
            collect_paths(then_arm, &child(path, 0), out);
            collect_paths(else_arm, &child(path, 1), out);
        }
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
            for (index, group) in groups.iter().enumerate() {
                collect_paths(
                    &group.arm,
                    &child(path, u32::try_from(index).unwrap_or(u32::MAX)),
                    out,
                );
            }
        }
        Region::Loop { body, .. } => {
            for (index, region) in body.iter().enumerate() {
                collect_paths(
                    region,
                    &child(path, u32::try_from(index).unwrap_or(u32::MAX)),
                    out,
                );
            }
        }
        // A `try`'s protected range and each of its clause bodies are regions of their own: every
        // one of them writes statements, so a slot used inside one is declared there.
        Region::Try { body, catches, .. } => {
            out.tries.insert(path.clone());
            collect_paths(body, &child(path, 0), out);
            for (index, clause) in catches.iter().enumerate() {
                out.catch_parameters.insert(
                    child(path, u32::try_from(index + 1).unwrap_or(u32::MAX)),
                    (clause.parameter(), clause.handler().clone()),
                );
                collect_paths(
                    clause.body(),
                    &child(path, u32::try_from(index + 1).unwrap_or(u32::MAX)),
                    out,
                );
            }
        }
        Region::Guard {
            plan,
            body,
            finally_body,
            enclosing_catch,
            ..
        } => {
            if body.is_some() || finally_body.is_some() || enclosing_catch.is_some() {
                out.tries.insert(path.clone());
                if matches!(plan.shape(), guard::Shape::MultiReturnLoopFinally { .. }) {
                    out.multi_return_guards.insert(path.clone());
                }
            }
            if let Some(body) = body {
                collect_paths(body, &child(path, 0), out);
            }
            if let Some(cleanup) = finally_body {
                collect_paths(cleanup, &child(path, 1), out);
            }
            if let Some(clause) = enclosing_catch {
                let clause_path = child(path, 2);
                out.catch_parameters.insert(
                    clause_path.clone(),
                    (clause.parameter(), clause.handler().clone()),
                );
                collect_paths(clause.body(), &clause_path, out);
            } else if let Some(clause) = plan.enclosing() {
                out.catch_parameters
                    .insert(path.clone(), (clause.parameter(), clause.handler().clone()));
                out.inline_guard_catches.insert(path.clone());
            }
        }
        Region::Sequence { regions } => {
            for (index, region) in regions.iter().enumerate() {
                collect_paths(
                    region,
                    &child(path, u32::try_from(index).unwrap_or(u32::MAX)),
                    out,
                );
            }
        }
        Region::Straight { .. }
        | Region::TwoExitReturn { .. }
        | Region::SharedTailEarlyReturn { .. }
        | Region::Fallback { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. } => {}
        // A composed continuation is this region's own statement sequence, so its blocks stand
        // at the same lexical path: the declaration the store consumer anchors and the reads the
        // continuation makes share one region path, which is what keeps a local's Boolean
        // evidence and its declaration placement in one place.
        Region::ShortCircuitValue { tail, .. } => {
            for region in tail {
                collect_paths(region, path, out);
            }
        }
    }
    if matches!(region, Region::Fallback { .. }) {
        out.fallbacks.insert(path.clone());
    }
    for block in own_blocks(region) {
        out.paths.entry(block).or_insert_with(|| path.clone());
    }
}

/// A top-level uncovered quote is outside every execution path only if the graph has no usable
/// entry into it. The canonical graph also states range-only exception edges for handlers whose
/// protected code cannot throw; those edges do not make the quoted handler live (P3 2.15).
pub(crate) fn dead_uncovered_quote(
    blocks: &[CanonicalBlockId],
    canonical: &CanonicalCfg,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let mut held = BTreeSet::new();
    for block in blocks {
        poll(budget, Some(block.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(block.bci()),
        )?;
        held.insert(block);
    }
    if held.is_empty()
        || canonical
            .blocks()
            .first()
            .is_some_and(|entry| held.contains(entry.id()))
    {
        return Ok(false);
    }
    for edge in canonical.edges() {
        poll(budget, Some(edge.to().bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(edge.to().bci()),
        )?;
        if !held.contains(edge.to()) || held.contains(edge.from()) {
            continue;
        }
        match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                for site in canonical.throw_sites() {
                    poll(budget, Some(site.bci()))?;
                    charge(
                        budget,
                        CountedBudgetDimension::AnalysisSteps,
                        1,
                        Some(site.bci()),
                    )?;
                    if site.block() == edge.from() && site.handlers().contains(&handler_ordinal) {
                        return Ok(false);
                    }
                }
            }
            CanonicalEdgeKind::Normal
            | CanonicalEdgeKind::Call { .. }
            | CanonicalEdgeKind::Return { .. } => return Ok(false),
        }
    }
    Ok(true)
}

/// The blocks a region writes the statements of, as opposed to the ones its nested regions own.
pub(crate) fn own_blocks(region: &Region) -> Vec<CanonicalBlockId> {
    match region {
        Region::Straight { blocks } | Region::GuardedTypeSwitch { blocks, .. } => blocks.clone(),
        Region::Sequence { .. } => Vec::new(),
        Region::If { prefix, branch, .. } => {
            let mut blocks = prefix.clone();
            blocks.push(branch.clone());
            blocks
        }
        Region::CompoundIf { prefix, tests, .. } => {
            let mut blocks = prefix.clone();
            blocks.extend(tests.iter().map(|test| test.block.clone()));
            blocks
        }
        Region::Switch { prefix, branch, .. } => {
            let mut blocks = prefix.clone();
            blocks.push(branch.clone());
            blocks
        }
        Region::StringSwitch { dispatch, .. } => dispatch.clone(),
        // The test block is the condition written *inside* the loop statement; the header belongs
        // to the body when the body claims it (`collect_paths` walks the body first).
        Region::Loop {
            form: LoopForm::Endless,
            ..
        } => Vec::new(),
        Region::Loop { header, tests, .. } => {
            let mut blocks = vec![header.clone()];
            blocks.extend(
                tests
                    .iter()
                    .map(|(test, _, _)| test.clone())
                    .filter(|test| test != header),
            );
            blocks
        }
        Region::LoopBreak { .. } | Region::LoopContinue { .. } | Region::SwitchBreak { .. } => {
            Vec::new()
        }
        Region::Fallback { blocks, .. } => blocks.clone(),
        Region::EntrySplitLoop { .. } => region.blocks().into_iter().cloned().collect(),
        Region::ShortCircuitValue {
            prefix,
            tests,
            gateways,
            true_producer,
            false_producer,
            consumer,
            ..
        } => {
            let mut blocks = prefix.clone();
            for (block, _) in tests {
                if !blocks.contains(block) {
                    blocks.push(block.clone());
                }
            }
            for (block, _) in gateways {
                if !blocks.contains(block) {
                    blocks.push(block.clone());
                }
            }
            for block in [true_producer, false_producer, consumer] {
                if !blocks.contains(block) {
                    blocks.push(block.clone());
                }
            }
            blocks
        }
        Region::TwoExitReturn { .. } | Region::SharedTailEarlyReturn { .. } => {
            region.blocks().into_iter().cloned().collect()
        }
        // A guarded statement writes its own header and the blocks of its body; every other block it
        // claims — the closes, the handlers, the later resources' initialisations — produces no
        // statement of its own, which is exactly what keeps a close from running twice.
        Region::Guard { prefix, plan, .. } => {
            let mut blocks = prefix.clone();
            blocks.extend(plan.owned().iter().cloned());
            blocks
        }
        // A `try` writes its protected range and every clause body: the handler entry is where a
        // clause body starts, and the store that fills the clause's parameter is written by the
        // clause's own header, not as a statement of the body.
        Region::Try {
            prefix,
            lead: _,
            body,
            catches,
            normal_exit_bci: _,
            transparent,
            ..
        } => {
            let mut blocks = prefix.clone();
            blocks.extend(body.blocks().into_iter().cloned());
            for clause in catches {
                blocks.extend(clause.body().blocks().into_iter().cloned());
            }
            if let Some(proof) = transparent {
                blocks.push(proof.block.clone());
            }
            blocks
        }
    }
}

/// Physical instruction starts a fallback region could not attach to a canonical block.
pub(crate) fn unaccounted_region_bcis(region: &Region) -> Vec<u32> {
    let mut bcis = Vec::new();
    match region {
        Region::Sequence { regions } => {
            for region in regions {
                bcis.extend(unaccounted_region_bcis(region));
            }
        }
        Region::If {
            then_arm, else_arm, ..
        } => {
            bcis.extend(unaccounted_region_bcis(then_arm));
            bcis.extend(unaccounted_region_bcis(else_arm));
        }
        Region::CompoundIf {
            then_arm, else_arm, ..
        } => {
            bcis.extend(unaccounted_region_bcis(then_arm));
            bcis.extend(unaccounted_region_bcis(else_arm));
        }
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
            for group in groups {
                bcis.extend(unaccounted_region_bcis(&group.arm));
            }
        }
        Region::Loop { body, .. } => {
            for region in body {
                bcis.extend(unaccounted_region_bcis(region));
            }
        }
        Region::Try { body, catches, .. } => {
            bcis.extend(unaccounted_region_bcis(body));
            for clause in catches {
                bcis.extend(unaccounted_region_bcis(clause.body()));
            }
        }
        Region::Guard {
            body,
            finally_body,
            enclosing_catch,
            ..
        } => {
            if let Some(body) = body {
                bcis.extend(unaccounted_region_bcis(body));
            }
            if let Some(cleanup) = finally_body {
                bcis.extend(unaccounted_region_bcis(cleanup));
            }
            if let Some(clause) = enclosing_catch {
                bcis.extend(unaccounted_region_bcis(clause.body()));
            }
        }
        Region::Fallback { reason, .. } => bcis.extend_from_slice(reason.unaccounted()),
        Region::ShortCircuitValue { tail, .. } => {
            for region in tail {
                bcis.extend(unaccounted_region_bcis(region));
            }
        }
        Region::TwoExitReturn { .. } | Region::SharedTailEarlyReturn { .. } => {}
        Region::Straight { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. } => {}
    }
    bcis
}
