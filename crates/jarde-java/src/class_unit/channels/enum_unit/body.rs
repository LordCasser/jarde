//! Constant-specific-body enum relations, nest/sealed verification, owner-reference census,
//! child override validation, and group proof assembly.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    AttributeShell, ClassMemberFacts, CpEntryFacts, CpEntryKind, MemberHeader, attribute_facts,
    class_constant_pool, cp_class_name, cp_entry, method_code_facts,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ExecutionReport, JvmBytes, Location, MemberBodyEvidence, PhysicalDefinitionId,
    PhysicalMethodId, SymbolRef, TerminationReason,
};

use crate::class_unit::channels::enum_unit::{
    EnumCodeInstruction, EnumCodeReference, EnumMethodCodeCandidate, EnumUserParameter,
};
use crate::class_unit::source_model::{
    ClassSourceAssemblyContext, ClassSourceDeclaration, ClassSourceField, ClassSourceMethod,
    ClassSourceOutcome, ClassSourceReport, ProvedEnumBodyConstant, ProvedEnumConstantBodyGroup,
    read_class_source_assembly_context,
};
use crate::class_unit::{EnumConstructorSignatures, member_identity, merge_execution};
use crate::port::{
    CensusConsumer, CensusOperation, CensusOwnerTarget, ClassScopeCensusPort, OwnerCensusOutcome,
    OwnerCensusScan,
};
use crate::report::{AnonymousAllocationScan, ClassInitializerCandidates};
use crate::source_proof::{
    EnumConstantCtorAccess, PendingEnumConstantBodyGroupShape, PendingEnumConstructorEdge,
    enum_body_interface_member, enum_constant_child_header_is_supported,
    enum_constant_child_method_is_supported, enum_constant_child_recovery_is_supported,
    enum_constant_child_visibility_is_supported, internal_package, java_code_name_spans,
    prepare_enum_body_candidate, prove_enum_body_candidate_shape, prove_enum_constant_body_group,
    prove_enum_constant_child_relation, prove_enum_constructor_instructions,
};

/// Verified JVMS §5.4.4 nest host identity for a JEP 181 nestmate constant-body enum subclass.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedEnumNestHost {
    pub definition: PhysicalDefinitionId,
    /// Whether the verified shared enclosing nest host (distinct from `enum_definition`) declares
    /// a unique anonymous `InnerClasses` row for this constant subclass (required by JVMS §4.7.6
    /// when the enclosing host's `NestMembers` references `CONSTANT_Class Outer$Op$N`).
    pub has_anonymous_inner_row: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct EnumClassNestAndSealedFacts {
    nest_host: Option<Vec<u8>>,
    nest_members: Option<Vec<Vec<u8>>>,
    permitted_subclasses: Option<Vec<Vec<u8>>>,
}

/// On-demand reader for `NestHost`, `NestMembers`, and `PermittedSubclasses` used exclusively
/// inside enum constant-body relation resolution so non-enum classes pay zero extra attribute
/// reads or budget.
fn read_enum_nest_and_sealed_facts(
    class_bytes: &[u8],
    attributes: &[AttributeShell],
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<std::result::Result<EnumClassNestAndSealedFacts, String>> {
    let shells: Vec<_> = attributes
        .iter()
        .filter(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"NestHost" | b"NestMembers" | b"PermittedSubclasses"
            )
        })
        .cloned()
        .collect();
    if shells.is_empty() {
        return Ok(Ok(EnumClassNestAndSealedFacts::default()));
    }
    let has_nest_members = shells
        .iter()
        .any(|attribute| attribute.name.raw().0.as_slice() == b"NestMembers");
    let has_permitted_subclasses = shells
        .iter()
        .any(|attribute| attribute.name.raw().0.as_slice() == b"PermittedSubclasses");
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(shells.len()).unwrap_or(u64::MAX),
    )?;
    match attribute_facts(class_bytes, &shells, pool, budget) {
        Ok(facts) => Ok(Ok(EnumClassNestAndSealedFacts {
            nest_host: facts.nest_host.map(|host| host.0),
            nest_members: has_nest_members
                .then(|| facts.nest_members.into_iter().map(|m| m.0).collect()),
            permitted_subclasses: has_permitted_subclasses.then(|| {
                facts
                    .permitted_subclasses
                    .into_iter()
                    .map(|p| p.0)
                    .collect()
            }),
        })),
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
        Err(error) => Ok(Err(format!(
            "failed to read NestHost/NestMembers/PermittedSubclasses: {error}"
        ))),
    }
}

/// Read unique anonymous-shaped `InnerClasses` owners (`outer_class_index == 0 && inner_name == None`)
/// from a verified shared enclosing nest host class.
fn read_host_anonymous_inner_owners(
    host_bytes: &[u8],
    host_attributes: &[AttributeShell],
    host_pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<std::result::Result<Vec<Vec<u8>>, String>> {
    let shells: Vec<_> = host_attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0.as_slice() == b"InnerClasses")
        .cloned()
        .collect();
    if shells.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(shells.len()).unwrap_or(u64::MAX),
    )?;
    let facts = match attribute_facts(host_bytes, &shells, host_pool, budget) {
        Ok(facts) => facts,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
            return Err(error);
        }
        Err(error) => {
            return Ok(Err(format!(
                "failed to read nest host InnerClasses: {error}"
            )));
        }
    };
    let mut rows = BTreeMap::<Vec<u8>, (usize, bool)>::new();
    for row in &facts.inner_classes {
        budget.poll()?;
        if let Ok(name) = cp_class_name(host_pool, row.class_index) {
            let entry = rows.entry(name.0).or_insert((0, false));
            entry.0 += 1;
            entry.1 = row.outer_class_index == 0 && row.inner_name.is_none();
        }
    }
    Ok(Ok(rows
        .into_iter()
        .filter_map(|(owner, (count, anonymous))| (count == 1 && anonymous).then_some(owner))
        .collect()))
}

/// Exhaustive owner-reference census summary retained on a pending enum constant-body relation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PendingEnumConstantBodyUseCensus {
    pub scans: Vec<PendingEnumConstantBodyUseScan>,
    pub exclusive: bool,
    pub refusal: Option<String>,
}

pub type PendingEnumConstantBodyUseScan = OwnerCensusScan;

/// Resolve only the subclass named by a verified allocation retained from this class-source
/// run. These are private candidates for the later exclusivity/body proof; they never authorize a
/// source projection by themselves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingEnumConstantBodyRelation {
    pub field_index: u64,
    pub allocation_bci: u32,
    pub constructor_bci: u32,
    pub constructor_descriptor: Vec<u8>,
    pub subclass_owner: Vec<u8>,
    pub subclass: PhysicalDefinitionId,
    /// Anonymous-shaped typed InnerClasses rows in this selected child's own class file.
    /// The census only uses rows naming another selected child of this same constant group.
    pub anonymous_inner_owners: Vec<Vec<u8>>,
    /// Declared `(name, descriptor)` method pairs on the selected child class itself, used by the
    /// census to distinguish inherited parent static helpers from child-declared methods.
    pub child_declared_methods: Vec<(Vec<u8>, Vec<u8>)>,
    /// Verified JVMS §5.4.4 nest host when this constant group uses `NestmateDirectPrivate`.
    pub verified_nest_host: Option<VerifiedEnumNestHost>,
    /// Whether this constant subclass is uniquely declared in the parent enum's verified
    /// JDK 17+ `PermittedSubclasses` attribute.
    pub permitted_by_enum: bool,
    /// Exhaustive, selected-input owner references. `exclusive` is only a use-site conclusion;
    /// constructor arguments, stack aliases and source projection remain unproved.
    pub use_census: PendingEnumConstantBodyUseCensus,
    /// Same-run physical facts that establish the narrow constant-body enum shape.
    pub group_shape: PendingEnumConstantBodyGroupShape,
    /// Exact selected child Code edge to the already identified access constructor.
    pub constructor_bridge: std::result::Result<PendingEnumConstructorEdge, String>,
    /// Typed Code evidence for each potential override, including the exception table.
    pub child_code_evidence: std::result::Result<(), String>,
    /// The selected child's complete physical method results, admitted only after every
    /// source-visible member has passed the bounded body and declaration proof.
    pub body_proof: Option<std::result::Result<Arc<[ClassSourceMethod]>, String>>,
}

/// Expected super-constructor target for proving an enum constant's physical constructor.
pub struct EnumConstructorTarget<'a> {
    pub enum_owner: &'a [u8],
    pub access_descriptor: &'a [u8],
    pub parameters: &'a [EnumUserParameter],
    pub marker: bool,
}

pub fn prove_enum_physical_constructor(
    bytes: &[u8],
    header: &MemberHeader,
    identity: PhysicalMethodId,
    pool: &[CpEntryFacts],
    target: EnumConstructorTarget<'_>,
    budget: &mut Budget,
) -> Result<std::result::Result<PendingEnumConstructorEdge, String>> {
    let EnumConstructorTarget {
        enum_owner,
        access_descriptor,
        parameters,
        marker,
    } = target;
    if !header
        .attributes
        .iter()
        .any(|attribute| attribute.name.raw().0 == b"Code")
    {
        return Ok(Err("the selected child constructor has no Code".to_owned()));
    }
    budget.charge(CountedBudgetDimension::MethodBodies, 1)?;
    let code = match method_code_facts(bytes, header, budget) {
        Ok(code) => code,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => return Err(error),
        Err(_) => {
            return Ok(Err(
                "the selected child constructor Code cannot be read".to_owned()
            ));
        }
    };
    match &code.execution {
        ExecutionReport::Cancelled { .. } => {
            return Err(Error::Cancelled {
                reason: "the selected child constructor Code read was cancelled".to_owned(),
            });
        }
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { dimension },
            ..
        } => {
            let counted = CountedBudgetDimension::try_from(*dimension).map_err(|()| {
                Error::unsupported(
                    "enum_constructor_code_stop",
                    "the child constructor Code read stopped on an uncounted dimension",
                )
            })?;
            let limit = budget.limits().counted_limit(counted);
            let consumed = match counted {
                CountedBudgetDimension::CodeBytes => budget.usage().code_bytes,
                CountedBudgetDimension::ResultItems => budget.usage().result_items,
                _ => 0,
            };
            return Err(Error::BudgetExceeded {
                dimension: *dimension,
                limit,
                consumed,
                requested: limit.saturating_sub(consumed).saturating_add(1),
            });
        }
        _ => {}
    }
    if code.stopped_at.is_some()
        || !matches!(code.execution, ExecutionReport::Complete { .. })
        || code.exception_handler_count != 0
        || !code.exception_handlers.is_empty()
        || code.instructions.len() != code.operands().len()
        || code
            .instructions
            .last()
            .is_none_or(|last| u64::from(last.bci) + u64::from(last.width) != code.code_span.length)
    {
        return Ok(Err(
            "the selected child constructor Code is incomplete".to_owned()
        ));
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
    )?;
    budget.charge(
        CountedBudgetDimension::IrItems,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
    )?;
    let mut instructions = Vec::with_capacity(code.instructions.len());
    for (instruction, operands) in code.instructions.iter().zip(code.operands()) {
        budget.poll()?;
        let reference = if let Some(index) = instruction.constant_pool_index {
            match cp_entry(pool, index).map(|entry| &entry.kind) {
                Ok(CpEntryKind::MethodRef {
                    owner,
                    name,
                    descriptor,
                    ..
                }) => Some(EnumCodeReference::Method {
                    owner: owner.0.clone(),
                    name: name.0.clone(),
                    descriptor: descriptor.0.clone(),
                    interface: false,
                }),
                _ => Some(EnumCodeReference::Other),
            }
        } else {
            None
        };
        instructions.push(EnumCodeInstruction {
            bci: instruction.bci,
            width: instruction.width,
            opcode: instruction.opcode,
            immediate: operands.immediate,
            local: operands.local.map(|local| local.index),
            increment: operands.increment,
            interface_count: operands.interface_count,
            reference,
            branch_target_bci: None,
        });
    }
    let result = prove_enum_constructor_instructions(
        &instructions,
        enum_owner,
        access_descriptor,
        parameters,
        marker,
    )
    .map(|call_bci| PendingEnumConstructorEdge {
        caller: identity,
        call_bci,
        target_owner: enum_owner.to_vec(),
        target_descriptor: access_descriptor.to_vec(),
        assigned_field: None,
    });
    Ok(result)
}

/// Resolve every constant-specific subclass relation for an enum whose ordinary constant group
/// refused. Dependency reads go through `resolve_dependency`.
pub type EnumConstantBodyRelations = (Vec<PendingEnumConstantBodyRelation>, Option<Vec<Vec<u8>>>);

/// Borrowed class-level facts for resolving constant-specific subclass relations on an enum.
pub struct EnumConstantBodyRelationInput<'a> {
    pub enum_definition: &'a PhysicalDefinitionId,
    pub enum_bytes: &'a [u8],
    pub enum_attributes: &'a [AttributeShell],
    pub enum_nesting: &'a ClassSourceAssemblyContext,
    pub enum_pool: &'a [CpEntryFacts],
    pub enum_owner: &'a [u8],
    pub enum_access_flags: u16,
    pub enum_interfaces: &'a [Vec<u8>],
    pub fields: &'a [MemberHeader],
    pub source_fields: &'a [ClassSourceField],
    pub methods: &'a [MemberHeader],
    pub code_candidates: &'a [EnumMethodCodeCandidate],
    pub allocation_scans: &'a [(PhysicalMethodId, Option<AnonymousAllocationScan>)],
}

pub fn resolve_enum_constant_body_relations<FResolve>(
    input: EnumConstantBodyRelationInput<'_>,
    mut resolve_dependency: FResolve,
    budget: &mut Budget,
) -> Result<EnumConstantBodyRelations>
where
    FResolve: FnMut(
        &PhysicalMethodId,
        &[u8],
        &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Vec<u8>, ClassMemberFacts)>>,
{
    let EnumConstantBodyRelationInput {
        enum_definition,
        enum_bytes,
        enum_attributes,
        enum_nesting,
        enum_pool,
        enum_owner,
        enum_access_flags,
        enum_interfaces,
        fields,
        source_fields,
        methods,
        code_candidates,
        allocation_scans,
    } = input;
    let enum_major = enum_nesting.major_version.unwrap_or(0);
    let Some((
        clinit_identity,
        code,
        constructions,
        constant_shape,
        implicit_members,
        source_ctor,
        shared_source_parameters,
        constructors,
        ctor_access,
        abstract_methods,
        interface_owner,
    )) = prepare_enum_body_candidate(
        enum_owner,
        enum_major,
        enum_access_flags,
        enum_interfaces,
        fields,
        methods,
        code_candidates,
        allocation_scans,
        budget,
    )?
    else {
        return Ok((Vec::new(), None));
    };
    let mut interface_methods = Vec::new();
    if let Some(interface_owner) = interface_owner {
        let Some((_, _, interface_facts)) =
            resolve_dependency(clinit_identity, interface_owner, budget)?
        else {
            return Ok((Vec::new(), None));
        };
        let Some(member) =
            enum_body_interface_member(interface_facts.access_flags, &interface_facts.methods)
        else {
            return Ok((Vec::new(), None));
        };
        interface_methods.push(member);
    }
    let Some(group_shape) = prove_enum_body_candidate_shape(
        enum_owner,
        enum_access_flags,
        fields,
        methods,
        code_candidates,
        clinit_identity,
        code,
        constant_shape,
        implicit_members,
        &source_ctor,
        &shared_source_parameters,
        constructors,
        ctor_access,
        abstract_methods,
        interface_methods,
        |index| {
            source_fields
                .get(index)
                .is_some_and(|source| source.declaration.is_some())
        },
        budget,
    )?
    else {
        return Ok((Vec::new(), None));
    };

    // Read `NestHost`/`NestMembers`/`PermittedSubclasses` on-demand now that an enum constant-body
    // candidate shape has been established. Non-enum classes and ordinary enums never reach here.
    let Ok(enum_nest_sealed) =
        read_enum_nest_and_sealed_facts(enum_bytes, enum_attributes, enum_pool, budget)?
    else {
        return Ok((Vec::new(), None));
    };
    let anon_owners: Vec<&[u8]> = group_shape
        .constants
        .iter()
        .filter(|constant| constant.allocation_owner != enum_owner)
        .map(|constant| constant.allocation_owner.as_slice())
        .collect();
    let verified_enum_permitted: Option<Vec<Vec<u8>>> =
        if let Some(permitted_subclasses) = enum_nest_sealed.permitted_subclasses.as_ref() {
            let mut seen = HashSet::new();
            let all_unique = permitted_subclasses
                .iter()
                .all(|entry| seen.insert(entry.as_slice()));
            let every_permitted_is_anon = permitted_subclasses
                .iter()
                .all(|entry| anon_owners.contains(&entry.as_slice()));
            let every_anon_is_permitted = anon_owners
                .iter()
                .all(|owner| permitted_subclasses.iter().any(|p| p.as_slice() == *owner));
            if enum_major < 61
                || permitted_subclasses.is_empty()
                || !all_unique
                || !every_permitted_is_anon
                || !every_anon_is_permitted
            {
                return Ok((Vec::new(), None));
            }
            Some(permitted_subclasses.clone())
        } else {
            None
        };

    // Under `NestmateDirectPrivate`, resolve and verify the shared JVMS §5.4.4 nest host once
    // before validating each constant subclass child against it.
    type ResolvedNestHost = (PhysicalDefinitionId, Vec<u8>, Vec<Vec<u8>>, Vec<Vec<u8>>);
    let resolved_nest_host: Option<ResolvedNestHost> = match &group_shape.ctor_access {
        EnumConstantCtorAccess::SyntheticBridge { .. } => None,
        EnumConstantCtorAccess::NestmateDirectPrivate { .. } => {
            if enum_major < 55 {
                None
            } else if let Some(host_name) = enum_nest_sealed.nest_host.as_ref() {
                // Shared enclosing host `H` (nested enum `Outer$Op` + `Outer$Op$1`):
                // JVMS §4.7.28/29 forbids carrying both `NestHost` and `NestMembers` (even
                // empty), and JVMS §5.4.4 requires host and member in the same package.
                if enum_nest_sealed.nest_members.is_some()
                    || host_name.as_slice() == enum_owner
                    || internal_package(host_name.as_slice()) != internal_package(enum_owner)
                {
                    None
                } else if let Some((host_def, host_bytes, host_facts)) =
                    resolve_dependency(clinit_identity, host_name.as_slice(), budget)?
                {
                    let host_major = host_bytes
                        .get(6..8)
                        .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
                    if host_facts.stopped_at.is_some()
                        || host_facts.this_class.raw().0 != *host_name
                        || host_major < 55
                    {
                        None
                    } else {
                        let host_pool = match class_constant_pool(&host_bytes, budget) {
                            Ok(pool) => Some(pool),
                            Err(
                                error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. }),
                            ) => return Err(error),
                            Err(_) => None,
                        };
                        if let Some(host_pool) = host_pool {
                            match read_enum_nest_and_sealed_facts(
                                &host_bytes,
                                &host_facts.attributes,
                                &host_pool,
                                budget,
                            )? {
                                Ok(EnumClassNestAndSealedFacts {
                                    nest_host: None,
                                    nest_members: Some(host_members),
                                    ..
                                }) if host_members
                                    .iter()
                                    .filter(|m| m.as_slice() == enum_owner)
                                    .count()
                                    == 1 =>
                                {
                                    match read_host_anonymous_inner_owners(
                                        &host_bytes,
                                        &host_facts.attributes,
                                        &host_pool,
                                        budget,
                                    )? {
                                        Ok(host_anon_inners) => Some((
                                            host_def,
                                            host_name.clone(),
                                            host_members,
                                            host_anon_inners,
                                        )),
                                        Err(_) => None,
                                    }
                                }
                                _ => None,
                            }
                        } else {
                            None
                        }
                    }
                } else {
                    None
                }
            } else {
                // Top-level host: `enum` itself is the nest host and must declare `NestMembers`.
                enum_nest_sealed.nest_members.as_ref().map(|members| {
                    (
                        enum_definition.clone(),
                        enum_owner.to_vec(),
                        members.clone(),
                        Vec::new(),
                    )
                })
            }
        }
    };

    let mut relations = Vec::new();
    for (field_index, allocation, constructor_bci, descriptor) in constructions {
        if allocation.class.0.as_slice() == enum_owner {
            continue;
        }
        if internal_package(allocation.class.0.as_slice()) != internal_package(enum_owner) {
            continue;
        }
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let Some((definition, child_bytes, child_facts)) =
            resolve_dependency(clinit_identity, allocation.class.0.as_slice(), budget)?
        else {
            continue;
        };
        if child_facts.stopped_at.is_some()
            || child_facts.this_class.raw().0.as_slice() != allocation.class.0.as_slice()
            || child_facts
                .super_class
                .as_ref()
                .map(|name| name.raw().0.as_slice())
                != Some(enum_owner)
        {
            continue;
        }
        let nesting_shells: Vec<_> = child_facts
            .attributes
            .iter()
            .filter(|attribute| {
                matches!(
                    attribute.name.raw().0.as_slice(),
                    b"InnerClasses" | b"EnclosingMethod"
                )
            })
            .cloned()
            .collect();
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(nesting_shells.len()).unwrap_or(u64::MAX),
        )?;
        let child_pool = match class_constant_pool(&child_bytes, budget) {
            Ok(pool) => pool,
            Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                return Err(error);
            }
            Err(_) => continue,
        };
        let nesting = match read_class_source_assembly_context(
            &child_bytes,
            &nesting_shells,
            &child_pool,
            budget,
        ) {
            Ok(nesting) => nesting,
            Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                return Err(error);
            }
            Err(_) => continue,
        };
        let Some((anonymous_inner_owners, child_constructor)) = prove_enum_constant_child_relation(
            allocation.class.0.as_slice(),
            enum_owner,
            descriptor.as_slice(),
            &child_pool,
            &nesting.inner_classes,
            enum_pool,
            &enum_nesting.inner_classes,
            nesting.enclosing_method.as_ref(),
            &child_facts.methods,
            budget,
        )?
        else {
            continue;
        };
        let (constructor_bridge, verified_nest_host) = match &group_shape.ctor_access {
            EnumConstantCtorAccess::SyntheticBridge {
                bridge_descriptor, ..
            } => (
                prove_enum_physical_constructor(
                    &child_bytes,
                    child_constructor,
                    member_identity(&definition, child_constructor),
                    &child_pool,
                    EnumConstructorTarget {
                        enum_owner,
                        access_descriptor: bridge_descriptor,
                        parameters: &shared_source_parameters,
                        marker: true,
                    },
                    budget,
                )?,
                None,
            ),
            EnumConstantCtorAccess::NestmateDirectPrivate {
                private_descriptor, ..
            } => {
                let child_major = nesting.major_version.unwrap_or(0);
                let child_nest = read_enum_nest_and_sealed_facts(
                    &child_bytes,
                    &child_facts.attributes,
                    &child_pool,
                    budget,
                )?;
                let verified_host = match (&resolved_nest_host, child_nest) {
                    (
                        Some((host_def, host_owner, host_members, host_anon_inners)),
                        Ok(child_nest),
                    ) if enum_major >= 55
                        && child_major >= 55
                        && internal_package(allocation.class.0.as_slice())
                            == internal_package(enum_owner)
                        && internal_package(allocation.class.0.as_slice())
                            == internal_package(host_owner.as_slice())
                        && child_nest.nest_host.as_deref() == Some(host_owner.as_slice())
                        && child_nest.nest_members.is_none()
                        && child_nest.permitted_subclasses.is_none()
                        && host_members
                            .iter()
                            .filter(|member| member.as_slice() == allocation.class.0.as_slice())
                            .count()
                            == 1 =>
                    {
                        Some(VerifiedEnumNestHost {
                            definition: host_def.clone(),
                            has_anonymous_inner_row: host_anon_inners
                                .iter()
                                .any(|owner| owner.as_slice() == allocation.class.0.as_slice()),
                        })
                    }
                    _ => None,
                };
                if let Some(verified_host) = verified_host {
                    (
                        prove_enum_physical_constructor(
                            &child_bytes,
                            child_constructor,
                            member_identity(&definition, child_constructor),
                            &child_pool,
                            EnumConstructorTarget {
                                enum_owner,
                                access_descriptor: private_descriptor,
                                parameters: &shared_source_parameters,
                                marker: false,
                            },
                            budget,
                        )?,
                        Some(verified_host),
                    )
                } else {
                    (
                        Err(
                            "nestmate enum constant subclass failed JVMS §5.4.4 nest reciprocity"
                                .to_owned(),
                        ),
                        None,
                    )
                }
            }
        };
        let permitted_by_enum = verified_enum_permitted.as_ref().is_some_and(|permitted| {
            permitted
                .iter()
                .any(|entry| entry.as_slice() == allocation.class.0.as_slice())
        });
        let mut child_code_evidence = Ok(());
        for method in &child_facts.methods {
            budget.poll()?;
            if method.name.raw().0 == b"<init>" || method.name.raw().0 == b"<clinit>" {
                continue;
            }
            let code = match method_code_facts(&child_bytes, method, budget) {
                Ok(code) => code,
                Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                    return Err(error);
                }
                Err(error) => {
                    child_code_evidence =
                        Err(format!("child override Code could not be read: {error}"));
                    break;
                }
            };
            if code.stopped_at.is_some()
                || !matches!(code.execution, ExecutionReport::Complete { .. })
                || code.exception_handler_count != 0
                || !code.exception_handlers.is_empty()
            {
                child_code_evidence =
                    Err("child override has exceptional or incomplete Code".to_owned());
                break;
            }
        }
        let child_declared_methods = child_facts
            .methods
            .iter()
            .map(|method| {
                (
                    method.name.raw().0.clone(),
                    method.descriptor.raw().0.clone(),
                )
            })
            .collect();
        relations.push(PendingEnumConstantBodyRelation {
            field_index: u64::try_from(field_index).unwrap_or(u64::MAX),
            allocation_bci: allocation.head_bci,
            constructor_bci,
            constructor_descriptor: descriptor.clone(),
            subclass_owner: allocation.class.0.as_slice().to_vec(),
            subclass: definition,
            anonymous_inner_owners,
            child_declared_methods,
            verified_nest_host,
            permitted_by_enum,
            use_census: PendingEnumConstantBodyUseCensus::default(),
            group_shape: group_shape.clone(),
            constructor_bridge,
            child_code_evidence,
            body_proof: None,
        });
    }
    Ok((relations, verified_enum_permitted))
}

/// Validate a selected child class's already-recovered report as a constant-body enum subclass.
pub fn validate_enum_constant_child_report(
    child: &ClassSourceReport,
    relation: &PendingEnumConstantBodyRelation,
    enum_methods: &[MemberHeader],
    budget: &mut Budget,
) -> Result<(
    std::result::Result<Vec<ClassSourceMethod>, String>,
    ExecutionReport,
)> {
    let refuse = |reason: &str| Err(reason.to_owned());
    let execution = child.execution.clone();
    if !matches!(&execution, ExecutionReport::Complete { .. }) {
        return Ok((
            refuse("the selected child source did not complete"),
            execution,
        ));
    }
    if child.class != relation.subclass {
        return Ok((
            refuse("the selected child source changed physical identity"),
            execution,
        ));
    }
    if let Err(reason) =
        enum_constant_child_header_is_supported(child.declaration.is_some(), child.fields.len())
    {
        return Ok((refuse(reason), execution));
    }
    let code_count = child
        .methods
        .iter()
        .filter(|method| matches!(method.item.body, MemberBodyEvidence::CodeAttribute { .. }))
        .count();
    let body_runs: Vec<_> = child
        .coverage
        .artifact_structural
        .scanned
        .iter()
        .filter(|range| range.label == "class_source_bodies")
        .collect();
    if !matches!(body_runs.as_slice(), [range] if range.start == 0 && range.end == code_count as u64)
        || child
            .methods
            .iter()
            .any(|method| !matches!(&method.outcome, ClassSourceOutcome::Recovered { .. }))
    {
        return Ok((
            refuse("the selected child did not complete one run per Code member"),
            execution,
        ));
    }
    let expected_constructor = PhysicalMethodId {
        owner: relation.subclass.clone(),
        name: JvmBytes(b"<init>".to_vec()),
        descriptor: JvmBytes(relation.constructor_descriptor.clone()),
    };
    let mut constructors = 0;
    let mut overrides = Vec::new();
    for method in &child.methods {
        budget.poll()?;
        let name = method.item.name.raw().0.as_slice();
        if name == b"<init>" {
            constructors += 1;
            let allowed_ctor_flags = match relation.group_shape.ctor_access {
                EnumConstantCtorAccess::SyntheticBridge { .. } => method.item.access_flags == 0,
                EnumConstantCtorAccess::NestmateDirectPrivate { .. } => {
                    method.item.access_flags == 0 || method.item.access_flags == 0x0002
                }
            };
            if method.item.identity != expected_constructor
                || !allowed_ctor_flags
                || !matches!(&method.outcome, ClassSourceOutcome::Recovered { .. })
            {
                return Ok((
                    refuse("the child constructor is not the unique compiler constructor"),
                    execution,
                ));
            }
            continue;
        }
        if name == b"<clinit>" {
            return Ok((
                refuse("the selected child has class initialization"),
                execution,
            ));
        }
        let flags = method.item.access_flags;
        if let Err(reason) = enum_constant_child_method_is_supported(name, flags) {
            return Ok((refuse(reason), execution));
        }
        let matching_base: Vec<_> = enum_methods
            .iter()
            .filter(|base| {
                base.name.raw().0 == name
                    && base.descriptor.raw().0 == method.item.descriptor.raw().0
            })
            .collect();
        let interface_base: Vec<_> = relation
            .group_shape
            .interface_methods
            .iter()
            .filter(|base| base.name == name && base.descriptor == method.item.descriptor.raw().0)
            .collect();
        let base_flags = match (matching_base.as_slice(), interface_base.as_slice()) {
            ([base], []) => base.access_flags,
            ([], [base]) => base.access_flags,
            _ => {
                return Ok((
                    refuse("the selected child method has no unique base declaration"),
                    execution,
                ));
            }
        };
        if !enum_constant_child_visibility_is_supported(base_flags, flags) {
            return Ok((
                refuse("the child method cannot override its base declaration"),
                execution,
            ));
        }
        if !complete_enum_child_override(method) {
            return Ok((
                refuse("the child override body or declaration is not fully presentable"),
                execution,
            ));
        }
        if enum_child_override_leaks_subclass_name(&method.text, &relation.subclass_owner) {
            return Ok((
                refuse("the child override text leaks the anonymous enum subclass name"),
                execution,
            ));
        }
        overrides.push(method.clone());
    }
    if constructors != 1 || overrides.is_empty() {
        return Ok((
            refuse("the child does not have one constructor and source overrides"),
            execution,
        ));
    }
    Ok((Ok(overrides), execution))
}

fn enum_child_override_leaks_subclass_name(text: &str, subclass_owner: &[u8]) -> bool {
    let Some(raw_owner) = JvmBytes(subclass_owner.to_vec()).to_unicode() else {
        return true;
    };
    let dotted_owner = raw_owner.replace('/', ".");
    let simple_owner = raw_owner.rsplit('/').next().unwrap_or(raw_owner.as_str());
    let nested_simple = simple_owner.rsplit_once('$').and_then(|(prefix, suffix)| {
        prefix
            .contains('$')
            .then(|| format!("{}${suffix}", prefix.rsplit('$').next().unwrap_or(prefix)))
    });
    let mut needles = vec![raw_owner.as_str(), dotted_owner.as_str(), simple_owner];
    if let Some(nested) = nested_simple.as_deref() {
        needles.push(nested);
    }
    needles.dedup();
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        match java_code_name_spans(text, needle) {
            None => return true,
            Some(spans) if !spans.is_empty() => return true,
            Some(_) => {}
        }
    }
    false
}

pub fn complete_enum_child_override(method: &ClassSourceMethod) -> bool {
    let ClassSourceOutcome::Recovered { report, analysis } = &method.outcome else {
        return false;
    };
    enum_constant_child_recovery_is_supported(
        report,
        &analysis.execution,
        method.declaration.is_some(),
        method.markers.is_empty(),
    )
}

/// Borrowed inputs for proving a class-source constant-body enum group.
pub struct EnumConstantBodyGroupInput<'a> {
    pub declaration: &'a ClassSourceDeclaration,
    pub source_fields: &'a [ClassSourceField],
    pub source_methods: &'a [ClassSourceMethod],
    pub constructor_signatures: &'a EnumConstructorSignatures,
    pub codes: &'a [EnumMethodCodeCandidate],
    pub initializers: &'a [ClassInitializerCandidates],
    pub relations: &'a [PendingEnumConstantBodyRelation],
}

/// Supply the selected root-owned records to Java's complete constant-body enum group policy.
pub fn prove_class_source_enum_constant_body_group(
    input: EnumConstantBodyGroupInput<'_>,
    budget: &mut Budget,
) -> Result<std::result::Result<ProvedEnumConstantBodyGroup, String>> {
    let EnumConstantBodyGroupInput {
        declaration,
        source_fields,
        source_methods,
        constructor_signatures,
        codes,
        initializers,
        relations,
    } = input;
    prove_enum_constant_body_group(
        (
            declaration.item.declaration.this_class.raw().0.as_slice(),
            &declaration.item.definition,
            &declaration.name,
        ),
        source_fields,
        source_methods,
        codes,
        initializers,
        relations,
        |method| {
            let signature = constructor_signatures.of(&method.item.identity, method.item.index);
            (
                (
                    method.item.index,
                    &method.item.identity,
                    &method.item.name,
                    &method.item.descriptor,
                    matches!(method.item.body, MemberBodyEvidence::CodeAttribute { .. }),
                    method.no_body_kind,
                    matches!(method.outcome, ClassSourceOutcome::NoBody),
                    method.declaration.is_some(),
                ),
                match &method.outcome {
                    ClassSourceOutcome::Recovered { report, analysis } => {
                        Some((report, &analysis.execution))
                    }
                    _ => None,
                },
                (
                    method.markers.as_slice(),
                    signature.source_tail(),
                    signature.erasure_refused(),
                    &method.annotations,
                    &method.parameter_annotations,
                    &method.type_annotations,
                ),
            )
        },
        |field| {
            (
                &field.item.identity.owner,
                &field.item.name,
                &field.item.descriptor,
                field.item.access_flags,
                field.declaration.is_some(),
                field.markers.as_slice(),
            )
        },
        |relation| {
            (
                &relation.group_shape,
                relation.field_index,
                relation.allocation_bci,
                relation.constructor_bci,
                relation.constructor_descriptor.as_slice(),
                relation.subclass_owner.as_slice(),
                &relation.subclass,
                relation.use_census.exclusive,
                relation.use_census.refusal.is_some(),
                &relation.constructor_bridge,
                relation.body_proof.as_ref(),
            )
        },
        |field_index,
         allocation_bci,
         constructor_bci,
         field_write_bci,
         source_arguments,
         subclass,
         methods| ProvedEnumBodyConstant {
            field_index,
            allocation_bci,
            constructor_bci,
            field_write_bci,
            source_arguments: source_arguments.to_vec(),
            subclass: subclass.cloned(),
            methods: methods.cloned(),
        },
        budget,
    )
    .map(|result| {
        result.map(|(constants, constructor_text, constructor_user_tail)| {
            ProvedEnumConstantBodyGroup {
                constants,
                constructor_text,
                constructor_user_tail,
            }
        })
    })
}

/// Census each selected input through [`ClassScopeCensusPort`]. A relation is exclusive only when
/// every selected range was fully read and its entire owner-reference set has an explanation.
pub fn census_enum_constant_body_uses<C: ClassScopeCensusPort>(
    census_port: &mut C,
    load_root_count: usize,
    enum_definition: &PhysicalDefinitionId,
    enum_methods: &[MemberHeader],
    relations: &mut [PendingEnumConstantBodyRelation],
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<()> {
    if relations.is_empty() {
        return Ok(());
    }
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(load_root_count + relations.len()).unwrap_or(u64::MAX),
    )?;
    let clinit = PhysicalMethodId {
        owner: enum_definition.clone(),
        name: JvmBytes(b"<clinit>".to_vec()),
        descriptor: JvmBytes(b"()V".to_vec()),
    };
    let selected_children: Vec<_> = relations
        .iter()
        .map(|relation| {
            (
                relation.subclass.clone(),
                relation.subclass_owner.clone(),
                relation.anonymous_inner_owners.clone(),
            )
        })
        .collect();
    for relation in relations {
        let census = &mut relation.use_census;
        let mut new_count = 0;
        let mut constructor_count = 0;
        let mut access_descriptor_count = 0;
        let mut nest_members_count = 0;
        let mut permitted_subclasses_count = 0;
        let scans = match census_port.census_owner_references(&relation.subclass_owner, budget)? {
            OwnerCensusOutcome::ScopeUnscannable => {
                census.refusal.get_or_insert_with(|| {
                    "a selected input root cannot be completely scanned".to_owned()
                });
                Vec::new()
            }
            OwnerCensusOutcome::SnapshotMissing { scans } => {
                census
                    .refusal
                    .get_or_insert_with(|| "a selected input snapshot was not provided".to_owned());
                scans
            }
            OwnerCensusOutcome::Scanned { scans } => scans,
        };
        for scan in scans {
            if !scan.is_complete() {
                census.refusal.get_or_insert_with(|| {
                    "the selected input owner scan is incomplete".to_owned()
                });
            }
            for item in &scan.hits {
                let allowed_code = match (&item.location, &item.target) {
                    (
                        Location::Code { method, bci },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                    ) if method == &clinit
                        && *bci == relation.allocation_bci
                        && owner.0 == relation.subclass_owner
                        && item.operation == CensusOperation::New
                        && item.consumer == Some(CensusConsumer::Type)
                        && item.evidence_bci == Some(*bci)
                        && item.evidence_opcode == Some(0xbb) =>
                    {
                        new_count += 1;
                        true
                    }
                    (
                        Location::Code { method, bci },
                        CensusOwnerTarget::Symbol(SymbolRef::Method {
                            owner,
                            name,
                            descriptor,
                        }),
                    ) if method == &clinit
                        && *bci == relation.constructor_bci
                        && owner.0 == relation.subclass_owner
                        && name.0 == b"<init>"
                        && descriptor.0 == relation.constructor_descriptor
                        && item.operation == CensusOperation::InvokeSpecial
                        && item.consumer == Some(CensusConsumer::Invocation)
                        && item.evidence_bci == Some(*bci)
                        && item.evidence_opcode == Some(0xb7) =>
                    {
                        constructor_count += 1;
                        true
                    }
                    // Self-owner `invokestatic` inside the constant subclass calling a static
                    // helper inherited from the parent enum (e.g. `FieldNamingPolicy$2` calling
                    // `separateCamelCase`). External callers, sibling subclasses, child-declared
                    // methods, implicit enum helpers (`values`/`valueOf`/`$values`), and all field
                    // accesses (`GetStatic`) stay refused.
                    (
                        Location::Code { method, bci },
                        CensusOwnerTarget::Symbol(SymbolRef::Method {
                            owner,
                            name,
                            descriptor,
                        }),
                    ) if method.owner == relation.subclass
                        && owner.0 == relation.subclass_owner
                        && item.operation == CensusOperation::InvokeStatic
                        && item.consumer == Some(CensusConsumer::Invocation)
                        && item.evidence_bci == Some(*bci)
                        && item.evidence_opcode == Some(0xb8)
                        && !matches!(
                            name.0.as_slice(),
                            b"values" | b"valueOf" | b"$values" | b"<clinit>" | b"<init>"
                        )
                        && !relation.child_declared_methods.iter().any(
                            |(child_name, child_descriptor)| {
                                child_name == &name.0 && child_descriptor == &descriptor.0
                            },
                        )
                        && {
                            const ACC_PRIVATE: u16 = 0x0002;
                            const ACC_STATIC: u16 = 0x0008;
                            const ACC_BRIDGE: u16 = 0x0040;
                            const ACC_ABSTRACT: u16 = 0x0400;
                            const ACC_SYNTHETIC: u16 = 0x1000;
                            let matching: Vec<_> = enum_methods
                                .iter()
                                .filter(|declared| {
                                    declared.name.raw().0 == name.0
                                        && declared.descriptor.raw().0 == descriptor.0
                                })
                                .collect();
                            matches!(
                                matching.as_slice(),
                                [declared]
                                    if declared.access_flags & ACC_STATIC != 0
                                        && declared.access_flags
                                            & (ACC_PRIVATE
                                                | ACC_BRIDGE
                                                | ACC_ABSTRACT
                                                | ACC_SYNTHETIC)
                                            == 0
                            )
                        } =>
                    {
                        true
                    }
                    _ => false,
                };
                let allowed_nesting = matches!(
                    (&item.location, &item.target),
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                    ) if owner.0 == relation.subclass_owner
                        && item.operation == CensusOperation::InnerClass
                        && item.consumer == Some(CensusConsumer::InnerNest)
                        && (definition == enum_definition
                            || definition == &relation.subclass
                            || relation.verified_nest_host.as_ref().is_some_and(|host| {
                                &host.definition == definition && host.has_anonymous_inner_row
                            })
                            || selected_children.iter().any(|(selected, _, rows)| {
                                selected == definition
                                    && rows.contains(&relation.subclass_owner)
                            }))
                );
                let allowed_access_descriptor = matches!(
                    (&item.location, &item.target),
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                    ) if definition == enum_definition
                        && owner.0 == relation.subclass_owner
                        && item.operation == CensusOperation::MethodDescriptor
                        && item.consumer == Some(CensusConsumer::Type)
                        && matches!(
                            &relation.group_shape.ctor_access,
                            EnumConstantCtorAccess::SyntheticBridge {
                                marker_owner,
                                ..
                            } if marker_owner.as_slice() == relation.subclass_owner.as_slice()
                        )
                );
                if allowed_access_descriptor {
                    access_descriptor_count += 1;
                }
                let allowed_nest_members = matches!(
                    (&item.location, &item.target),
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                    ) if owner.0 == relation.subclass_owner
                        && item.operation == CensusOperation::NestMembers
                        && item.consumer == Some(CensusConsumer::InnerNest)
                        && matches!(
                            relation.group_shape.ctor_access,
                            EnumConstantCtorAccess::NestmateDirectPrivate { .. }
                        )
                        && relation
                            .verified_nest_host
                            .as_ref()
                            .is_some_and(|host| &host.definition == definition)
                );
                if allowed_nest_members {
                    nest_members_count += 1;
                }
                let allowed_permitted_subclasses = matches!(
                    (&item.location, &item.target),
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                    ) if definition == enum_definition
                        && owner.0 == relation.subclass_owner
                        && item.operation == CensusOperation::PermittedSubclasses
                        && item.consumer == Some(CensusConsumer::InnerNest)
                        && relation.permitted_by_enum
                );
                if allowed_permitted_subclasses {
                    permitted_subclasses_count += 1;
                }
                if !item.exact
                    || !(allowed_code
                        || allowed_nesting
                        || allowed_access_descriptor
                        || allowed_nest_members
                        || allowed_permitted_subclasses)
                {
                    census.refusal.get_or_insert_with(|| {
                        "the subclass has an additional owner use".to_owned()
                    });
                }
            }
            merge_execution(execution, scan.execution.clone());
            census.scans.push(scan);
        }
        if new_count != 1 || constructor_count != 1 {
            census.refusal.get_or_insert_with(|| {
                "the exact enum construction uses were not unique".to_owned()
            });
        }
        let has_access_marker = matches!(
            &relation.group_shape.ctor_access,
            EnumConstantCtorAccess::SyntheticBridge {
                marker_owner,
                ..
            } if marker_owner.as_slice() == relation.subclass_owner.as_slice()
        );
        if access_descriptor_count != usize::from(has_access_marker) {
            census.refusal.get_or_insert_with(|| {
                "the access constructor descriptor use is not unique".to_owned()
            });
        }
        if matches!(
            relation.group_shape.ctor_access,
            EnumConstantCtorAccess::NestmateDirectPrivate { .. }
        ) && relation.verified_nest_host.is_some()
            && nest_members_count != 1
        {
            census
                .refusal
                .get_or_insert_with(|| "the nestmate NestMembers use is not unique".to_owned());
        }
        if permitted_subclasses_count != usize::from(relation.permitted_by_enum) {
            census
                .refusal
                .get_or_insert_with(|| "the PermittedSubclasses use is not unique".to_owned());
        }
        census.exclusive = census.refusal.is_none();
    }
    Ok(())
}
