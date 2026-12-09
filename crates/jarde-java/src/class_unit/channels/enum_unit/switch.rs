//! Cross-class enum-switch map preparation, proving, staging, and exclusive helper folding channel.

use std::collections::{BTreeMap, BTreeSet};

use jarde_jvm::method_ir::MethodIrAnalysis;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    ClassMemberFacts, DescriptorKind, attribute_facts, class_constant_pool, cp_class_name,
    descriptor_facts, descriptor_types,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Diagnostic, ExecutionReport, JvmBytes, Location, PhysicalDefinitionId, PhysicalMethodId,
    SymbolRef,
};

use crate::class_unit::source_model::{
    ClassSourceMemberFamily, ClassSourceMemberProjection, ClassSourceMethod,
    ClassSourceNestedAnnotationFamily, ClassSourceNestedAnnotationProjection,
    ClassSourceNestedEnumFamily, ClassSourceNestedEnumProjection, ClassSourceOutcome,
    ClassSourceReport,
};
use crate::class_unit::{EnumSwitchTableSite, ends_the_request, merge_execution};
use crate::enumswitch::ClassSourceEnumSwitchCandidate;
use crate::port::{
    CensusConsumer, CensusOperation, CensusOwnerTarget, ClassScopeCensusPort, OwnerCensusOutcome,
};
use crate::report::ClassSourceEnumSwitchFieldUse;
use crate::source_proof::{
    ClassSourceEnumSwitchProof, PreparedEnumSwitchMap, ProvedEnumSwitchMap,
    enum_access_constructor_marker_owner,
    prepare_class_source_enum_switch as prepare_enum_switch_core,
    prove_prepared_enum_switch_maps as prove_prepared_enum_switch_maps_core,
    stage_class_source_enum_switch_groups as stage_enum_switch_groups_core,
};

/// Narrow dependency and test-policy callbacks for staging enum-switch method groups.
pub trait EnumSwitchEnvironment {
    type Failure: From<Error> + std::fmt::Display;

    fn resolve_header(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> std::result::Result<Option<(PhysicalDefinitionId, ClassMemberFacts)>, Self::Failure>;

    fn analyze_method(
        &mut self,
        method: &PhysicalMethodId,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> std::result::Result<MethodIrAnalysis, Self::Failure>;

    fn analyze_helper_initializer(
        &mut self,
        initializer: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> std::result::Result<MethodIrAnalysis, Self::Failure>;

    fn on_stop(&mut self, failure: Self::Failure, execution: &mut ExecutionReport, budget: &Budget);

    fn on_prepared(
        &mut self,
        _prepared: &mut [(usize, PreparedEnumSwitchMap)],
        _budget: &mut Budget,
    ) {
    }

    fn on_maps(
        &mut self,
        _results: &mut [std::result::Result<ProvedEnumSwitchMap, String>],
        _budget: &mut Budget,
    ) {
    }

    fn placement_declaration<'a>(
        &self,
        _method: &PhysicalMethodId,
        declaration: Option<&'a str>,
    ) -> Option<&'a str> {
        declaration
    }
}

/// Borrowed read-only inputs for staging enum-switch method groups.
pub struct EnumSwitchStagingInput<'a> {
    pub has_cross_class_scope: bool,
    pub target: &'a PhysicalDefinitionId,
    pub complete: bool,
    pub methods: &'a [ClassSourceMethod],
    pub candidates: &'a [ClassSourceEnumSwitchCandidate],
    pub field_uses: &'a [ClassSourceEnumSwitchFieldUse],
}

/// Prepare, prove, and stage all enum-switch method groups for one physical class.
pub fn stage_enum_switch_method_groups<E: EnumSwitchEnvironment>(
    input: EnumSwitchStagingInput<'_>,
    proofs: &mut Vec<ClassSourceEnumSwitchProof>,
    env: &mut E,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Option<(Vec<ClassSourceMethod>, Vec<usize>)> {
    let EnumSwitchStagingInput {
        has_cross_class_scope,
        target,
        complete,
        methods,
        candidates,
        field_uses,
    } = input;
    let env_cell = std::cell::RefCell::new(env);
    stage_enum_switch_groups_core(
        complete,
        methods,
        candidates,
        field_uses,
        proofs,
        execution,
        |candidates, execution, budget| {
            let mut env = env_cell.borrow_mut();
            prove_class_source_enum_switch_group(
                has_cross_class_scope,
                target,
                candidates,
                *env,
                execution,
                budget,
            )
        },
        |failure, execution, budget| {
            let mut env = env_cell.borrow_mut();
            env.on_stop(failure, execution, budget);
        },
        |method| {
            (
                &method.item.identity,
                match &method.outcome {
                    ClassSourceOutcome::Recovered { report, analysis } => {
                        Some((report.as_ref(), &analysis.execution))
                    }
                    _ => None,
                },
            )
        },
        |method| {
            let env = env_cell.borrow();
            let declaration =
                env.placement_declaration(&method.item.identity, method.declaration.as_deref());
            (declaration, method.markers.as_slice(), &method.annotations)
        },
        |method, text, markers| {
            method.text = text;
            method.markers = markers;
        },
        |method| match &mut method.outcome {
            ClassSourceOutcome::Recovered { report, .. } => Some(report.as_mut()),
            _ => None,
        },
        budget,
    )
}

fn prepare_class_source_enum_switch<E: EnumSwitchEnvironment>(
    has_cross_class_scope: bool,
    target: &PhysicalDefinitionId,
    candidate: &ClassSourceEnumSwitchCandidate,
    env: &mut E,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> std::result::Result<std::result::Result<PreparedEnumSwitchMap, String>, E::Failure> {
    let env_cell = std::cell::RefCell::new(env);
    prepare_enum_switch_core(
        has_cross_class_scope,
        target,
        candidate,
        execution,
        |enclosing, owner, execution, budget| {
            env_cell
                .borrow_mut()
                .resolve_header(enclosing, owner, execution, budget)
        },
        |facts| facts,
        |method, execution, budget| {
            env_cell
                .borrow_mut()
                .analyze_method(method, execution, budget)
        },
        budget,
    )
}

fn prove_class_source_enum_switch_group<E: EnumSwitchEnvironment>(
    has_cross_class_scope: bool,
    target: &PhysicalDefinitionId,
    candidates: &[ClassSourceEnumSwitchCandidate],
    env: &mut E,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> std::result::Result<Vec<std::result::Result<ProvedEnumSwitchMap, String>>, E::Failure> {
    let mut prepared = Vec::with_capacity(candidates.len());
    let mut results: Vec<Option<std::result::Result<ProvedEnumSwitchMap, String>>> =
        (0..candidates.len()).map(|_| None).collect();
    for (index, candidate) in candidates.iter().enumerate() {
        match prepare_class_source_enum_switch(
            has_cross_class_scope,
            target,
            candidate,
            env,
            execution,
            budget,
        )? {
            Ok(proof_input) => prepared.push((index, proof_input)),
            Err(reason) => results[index] = Some(Err(reason)),
        }
    }
    env.on_prepared(&mut prepared, budget);
    let results = prove_prepared_enum_switch_maps_core(
        candidates,
        prepared,
        results,
        |initializer, budget| env.analyze_helper_initializer(initializer, budget),
        budget,
    )?;
    let mut results = results
        .into_iter()
        .map(|result| {
            result.unwrap_or_else(|| Err("the enum map proof was not attempted".to_owned()))
        })
        .collect::<Vec<_>>();
    env.on_maps(&mut results, budget);
    Ok(results)
}

/// Borrowed read-only inputs for proving exclusively consumed synthetic `$SwitchMap` helpers.
pub struct FoldedEnumSwitchHelpersInput<'a> {
    pub owner_definition: &'a PhysicalDefinitionId,
    pub owner_this_class: &'a [u8],
    pub proofs: &'a [ClassSourceEnumSwitchProof],
    pub table_sites: &'a [EnumSwitchTableSite],
    pub folded_children: &'a [&'a ClassSourceReport],
}

/// Collect every child report already proved and projected into the owner's source text across
/// `member_family`, `nested_enum_family`, and `nested_annotation_family` recursively.
pub fn collect_projected_folded_children<'a>(
    member_family: &'a ClassSourceMemberFamily,
    nested_enum_family: &'a ClassSourceNestedEnumFamily,
    nested_annotation_family: &'a ClassSourceNestedAnnotationFamily,
) -> Vec<&'a ClassSourceReport> {
    let mut children = Vec::new();
    push_projected_children(
        member_family,
        nested_enum_family,
        nested_annotation_family,
        &mut children,
    );
    children
}

fn push_projected_children<'a>(
    member_family: &'a ClassSourceMemberFamily,
    nested_enum_family: &'a ClassSourceNestedEnumFamily,
    nested_annotation_family: &'a ClassSourceNestedAnnotationFamily,
    out: &mut Vec<&'a ClassSourceReport>,
) {
    match member_family {
        ClassSourceMemberFamily::Prepared {
            child,
            projection: ClassSourceMemberProjection::Projected { .. },
            ..
        } => {
            out.push(child);
            push_projected_children(
                &child.member_family,
                &child.nested_enum_family,
                &child.nested_annotation_family,
                out,
            );
        }
        ClassSourceMemberFamily::PreparedPair {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } => {
            for member in members.iter() {
                out.push(&member.child);
                push_projected_children(
                    &member.child.member_family,
                    &member.child.nested_enum_family,
                    &member.child.nested_annotation_family,
                    out,
                );
            }
        }
        ClassSourceMemberFamily::PreparedStatic {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        }
        | ClassSourceMemberFamily::PreparedFold {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } => {
            for member in members {
                out.push(&member.child);
                push_projected_children(
                    &member.child.member_family,
                    &member.child.nested_enum_family,
                    &member.child.nested_annotation_family,
                    out,
                );
            }
        }
        _ => {}
    }
    if let ClassSourceNestedEnumFamily::Prepared {
        child,
        projection: ClassSourceNestedEnumProjection::Projected { .. },
        ..
    } = nested_enum_family
    {
        out.push(child);
        push_projected_children(
            &child.member_family,
            &child.nested_enum_family,
            &child.nested_annotation_family,
            out,
        );
    }
    if let ClassSourceNestedAnnotationFamily::Prepared {
        child,
        projection: ClassSourceNestedAnnotationProjection::Projected { .. },
        ..
    } = nested_annotation_family
    {
        out.push(child);
        push_projected_children(
            &child.member_family,
            &child.nested_enum_family,
            &child.nested_annotation_family,
            out,
        );
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct ProvedTableSite {
    owner: PhysicalDefinitionId,
    method_name: Vec<u8>,
    method_descriptor: Vec<u8>,
    table_bci: u32,
    field_name: Vec<u8>,
}

impl ProvedTableSite {
    fn new(method: &PhysicalMethodId, table_bci: u32, field_name: &[u8]) -> Self {
        Self {
            owner: method.owner.clone(),
            method_name: method.name.0.clone(),
            method_descriptor: method.descriptor.0.clone(),
            table_bci,
            field_name: field_name.to_vec(),
        }
    }
}

#[derive(Default)]
struct FoldedEnumMarkerAllowance {
    expected_method_descriptors: BTreeMap<PhysicalDefinitionId, usize>,
    allowed_inner_class_owners: BTreeSet<PhysicalDefinitionId>,
}

struct HelperCensusExpectations<'a> {
    owner_definition: &'a PhysicalDefinitionId,
    helper_definition: &'a PhysicalDefinitionId,
    helper_this_class: &'a [u8],
    proved_fields: &'a BTreeSet<&'a [u8]>,
    proved_sites: &'a BTreeSet<ProvedTableSite>,
    marker_allowance: &'a FoldedEnumMarkerAllowance,
}

/// Prove which synthetic `$SwitchMap` helper classes referenced by `input.proofs` are exclusively
/// consumed by this class's projected enum switches (and, when reused by javac 8 as an
/// access-constructor marker token, its proved-folded nested enum bridges).
///
/// Classes without any projected enum-switch helper return immediately with zero reads and zero
/// census queries. Budget/cancellation stops propagate cleanly via `Err` or merged `execution`.
pub fn prove_folded_enum_switch_helpers<C, FRead>(
    input: FoldedEnumSwitchHelpersInput<'_>,
    census_port: &mut C,
    mut read_helper: FRead,
    execution: &mut ExecutionReport,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget,
) -> Result<Vec<PhysicalDefinitionId>>
where
    C: ClassScopeCensusPort,
    FRead: FnMut(&PhysicalDefinitionId, &mut Budget) -> Result<Option<(Vec<u8>, ClassMemberFacts)>>,
{
    if !input
        .proofs
        .iter()
        .any(|proof| proof.projected && proof.helper.is_some())
    {
        return Ok(Vec::new());
    }

    let mut refused_helpers: BTreeSet<&PhysicalDefinitionId> = BTreeSet::new();
    let mut refused_table_owners: BTreeSet<&[u8]> = BTreeSet::new();
    for proof in input.proofs {
        if !proof.projected {
            refused_table_owners.insert(proof.table_owner.0.as_slice());
            if let Some(helper) = &proof.helper {
                refused_helpers.insert(helper);
            }
        }
    }

    let mut candidates: BTreeSet<&PhysicalDefinitionId> = BTreeSet::new();
    for proof in input.proofs {
        if proof.projected
            && let Some(helper) = &proof.helper
            && helper != input.owner_definition
            && !refused_helpers.contains(helper)
        {
            candidates.insert(helper);
        }
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(candidates.len()).unwrap_or(u64::MAX),
    )?;

    let mut folded = Vec::new();
    for helper_definition in candidates {
        budget.poll()?;
        if !same_wave_container_and_variant(helper_definition, input.owner_definition) {
            continue;
        }
        let Some((proved_fields, proved_sites)) = collect_proved_helper_sites(
            input.owner_definition,
            helper_definition,
            input.proofs,
            input.table_sites,
        ) else {
            continue;
        };

        let (helper_bytes, helper_facts) = match read_helper(helper_definition, budget) {
            Ok(Some(pair)) => pair,
            Ok(None) => continue,
            Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                return Err(error);
            }
            Err(_) => continue,
        };
        let helper_this_class = helper_facts.this_class.raw().0.as_slice();
        if !is_direct_dollar_child(helper_this_class, input.owner_this_class)
            || refused_table_owners.contains(helper_this_class)
            || !input
                .proofs
                .iter()
                .filter(|proof| proof.projected && proof.helper.as_ref() == Some(helper_definition))
                .all(|proof| proof.table_owner.0.as_slice() == helper_this_class)
        {
            continue;
        }
        if !verify_switch_map_helper_structure(
            &helper_bytes,
            &helper_facts,
            input.owner_this_class,
            &proved_fields,
            budget,
        )? {
            continue;
        }

        let marker_allowance =
            build_folded_enum_marker_allowance(input.folded_children, helper_this_class);
        let outcome = census_port.census_owner_references(helper_this_class, budget)?;
        let scans = match outcome {
            OwnerCensusOutcome::ScopeUnscannable => continue,
            OwnerCensusOutcome::SnapshotMissing { scans } => {
                let mut stopped = false;
                for scan in &scans {
                    merge_execution(execution, scan.execution.clone());
                    if ends_the_request(&scan.execution) {
                        diagnostics.extend(scan.diagnostics.iter().cloned());
                        stopped = true;
                    }
                }
                if stopped {
                    break;
                }
                continue;
            }
            OwnerCensusOutcome::Scanned { scans } => scans,
        };
        let mut all_complete = !scans.is_empty();
        let mut stopped = false;
        for scan in &scans {
            merge_execution(execution, scan.execution.clone());
            if ends_the_request(&scan.execution) {
                diagnostics.extend(scan.diagnostics.iter().cloned());
                stopped = true;
            }
            if !scan.is_complete() {
                all_complete = false;
            }
        }
        if stopped {
            break;
        }
        if !all_complete {
            continue;
        }
        let expectations = HelperCensusExpectations {
            owner_definition: input.owner_definition,
            helper_definition,
            helper_this_class,
            proved_fields: &proved_fields,
            proved_sites: &proved_sites,
            marker_allowance: &marker_allowance,
        };
        if verify_helper_census_exclusivity(&scans, &expectations) {
            folded.push(helper_definition.clone());
        }
    }
    Ok(folded)
}

fn same_wave_container_and_variant(
    helper: &PhysicalDefinitionId,
    owner: &PhysicalDefinitionId,
) -> bool {
    helper != owner
        && helper.location.snapshot() == owner.location.snapshot()
        && helper.variant == owner.variant
        && helper.location.entry().map(|entry| &entry.origin)
            == owner.location.entry().map(|entry| &entry.origin)
}

fn is_direct_dollar_child(helper_this_class: &[u8], owner_this_class: &[u8]) -> bool {
    let Some(tail) = helper_this_class.strip_prefix(owner_this_class) else {
        return false;
    };
    let Some(suffix) = tail.strip_prefix(b"$") else {
        return false;
    };
    !suffix.is_empty() && !suffix.contains(&b'/')
}

fn collect_proved_helper_sites<'a>(
    owner_definition: &PhysicalDefinitionId,
    helper_definition: &PhysicalDefinitionId,
    proofs: &'a [ClassSourceEnumSwitchProof],
    table_sites: &[EnumSwitchTableSite],
) -> Option<(BTreeSet<&'a [u8]>, BTreeSet<ProvedTableSite>)> {
    let mut proved_fields: BTreeSet<&'a [u8]> = BTreeSet::new();
    let mut proved_sites: BTreeSet<ProvedTableSite> = BTreeSet::new();
    for proof in proofs {
        if !proof.projected || proof.helper.as_ref() != Some(helper_definition) {
            continue;
        }
        if &proof.member.owner != owner_definition {
            return None;
        }
        let mut matched: Option<&EnumSwitchTableSite> = None;
        for site in table_sites {
            if site.member == proof.member
                && site.switch_bci == proof.switch_bci
                && site.read_bci == proof.read_bci
                && site.table_owner == proof.table_owner
                && site.table_name == proof.table_name
            {
                if matched.is_some() {
                    return None;
                }
                matched = Some(site);
            }
        }
        let site = matched?;
        proved_fields.insert(proof.table_name.0.as_slice());
        proved_sites.insert(ProvedTableSite::new(
            &proof.member,
            site.table_bci,
            &proof.table_name.0,
        ));
    }
    (!proved_fields.is_empty() && !proved_sites.is_empty()).then_some((proved_fields, proved_sites))
}

fn verify_switch_map_helper_structure(
    helper_bytes: &[u8],
    helper_facts: &ClassMemberFacts,
    owner_this_class: &[u8],
    proved_fields: &BTreeSet<&[u8]>,
    budget: &mut Budget,
) -> Result<bool> {
    const ACC_PUBLIC: u16 = 0x0001;
    const ACC_STATIC: u16 = 0x0008;
    const ACC_FINAL: u16 = 0x0010;
    const ACC_INTERFACE: u16 = 0x0200;
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_SYNTHETIC: u16 = 0x1000;
    const ACC_ANNOTATION: u16 = 0x2000;
    const ACC_ENUM: u16 = 0x4000;
    const ACC_MODULE: u16 = 0x8000;

    if helper_facts.stopped_at.is_some()
        || u64::try_from(helper_facts.fields.len()).ok() != Some(helper_facts.field_count)
        || u64::try_from(helper_facts.methods.len()).ok() != Some(helper_facts.method_count)
    {
        return Ok(false);
    }
    if helper_facts.access_flags & ACC_SYNTHETIC == 0
        || helper_facts.access_flags
            & (ACC_INTERFACE | ACC_ENUM | ACC_ANNOTATION | ACC_MODULE | ACC_PUBLIC | ACC_ABSTRACT)
            != 0
    {
        return Ok(false);
    }
    if helper_facts
        .super_class
        .as_ref()
        .map(|super_class| super_class.raw().0.as_slice())
        != Some(b"java/lang/Object".as_slice())
        || !helper_facts.interfaces.is_empty()
    {
        return Ok(false);
    }

    let mut nesting_shells = Vec::new();
    for attr in &helper_facts.attributes {
        match attr.name.raw().0.as_slice() {
            b"RuntimeVisibleAnnotations"
            | b"RuntimeInvisibleAnnotations"
            | b"RuntimeVisibleTypeAnnotations"
            | b"RuntimeInvisibleTypeAnnotations"
            | b"NestMembers"
            | b"PermittedSubclasses"
            | b"Record"
            | b"Signature" => return Ok(false),
            b"EnclosingMethod" | b"NestHost" => nesting_shells.push(attr.clone()),
            _ => {}
        }
    }
    if nesting_shells.is_empty() {
        return Ok(false);
    }

    let helper_pool = match class_constant_pool(helper_bytes, budget) {
        Ok(pool) => pool,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => return Err(error),
        Err(_) => return Ok(false),
    };
    let attrs = match attribute_facts(helper_bytes, &nesting_shells, &helper_pool, budget) {
        Ok(attrs) => attrs,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => return Err(error),
        Err(_) => return Ok(false),
    };
    if attrs.enclosing_method.is_none() && attrs.nest_host.is_none() {
        return Ok(false);
    }
    if let Some(enclosing) = &attrs.enclosing_method {
        let Ok(enclosing_class) = cp_class_name(&helper_pool, enclosing.class_index) else {
            return Ok(false);
        };
        if enclosing_class.0.as_slice() != owner_this_class || enclosing.method_index != 0 {
            return Ok(false);
        }
    }
    if let Some(nest_host) = &attrs.nest_host
        && nest_host.0.as_slice() != owner_this_class
    {
        return Ok(false);
    }

    if helper_facts.fields.is_empty() {
        return Ok(false);
    }
    let expected_field_flags = ACC_STATIC | ACC_FINAL | ACC_SYNTHETIC;
    let mut seen_fields: BTreeSet<&[u8]> = BTreeSet::new();
    for field in &helper_facts.fields {
        if field.access_flags != expected_field_flags
            || field.descriptor.raw().0.as_slice() != b"[I"
        {
            return Ok(false);
        }
        if field.attributes.iter().any(|attr| {
            matches!(
                attr.name.raw().0.as_slice(),
                b"RuntimeVisibleAnnotations"
                    | b"RuntimeInvisibleAnnotations"
                    | b"RuntimeVisibleTypeAnnotations"
                    | b"RuntimeInvisibleTypeAnnotations"
                    | b"ConstantValue"
                    | b"Signature"
            )
        }) {
            return Ok(false);
        }
        let field_name = field.name.raw().0.as_slice();
        if !proved_fields.contains(field_name) || !seen_fields.insert(field_name) {
            return Ok(false);
        }
    }
    if seen_fields.len() != proved_fields.len() {
        return Ok(false);
    }

    let [method] = helper_facts.methods.as_slice() else {
        return Ok(false);
    };
    Ok(method.name.raw().0.as_slice() == b"<clinit>"
        && method.descriptor.raw().0.as_slice() == b"()V")
}

fn build_folded_enum_marker_allowance(
    folded_children: &[&ClassSourceReport],
    helper_this_class: &[u8],
) -> FoldedEnumMarkerAllowance {
    const ACC_SYNTHETIC: u16 = 0x1000;
    let mut allowance = FoldedEnumMarkerAllowance::default();
    'child: for child in folded_children {
        if !matches!(child.execution, ExecutionReport::Complete { .. }) {
            continue;
        }
        let Some(enum_proj) = &child.projection_inputs.enum_projection else {
            continue;
        };
        if allowance
            .expected_method_descriptors
            .contains_key(&child.class)
        {
            continue;
        }
        for field in &child.fields {
            let Ok(types) = descriptor_types(&field.item.descriptor.raw().0, DescriptorKind::Field)
            else {
                continue 'child;
            };
            if types.iter().any(|ty| ty.0.as_slice() == helper_this_class) {
                continue 'child;
            }
        }
        let mut expected_marker_ctors = 0usize;
        for method in &child.methods {
            let descriptor = &method.item.descriptor.raw().0;
            let Ok(types) = descriptor_types(descriptor, DescriptorKind::Method) else {
                continue 'child;
            };
            if !types.iter().any(|ty| ty.0.as_slice() == helper_this_class) {
                continue;
            }
            let Ok(parsed_descriptor) = descriptor_facts(descriptor, DescriptorKind::Method) else {
                continue 'child;
            };
            let occurrence_count = parsed_descriptor
                .components()
                .filter(|component| {
                    component
                        .object_name()
                        .is_some_and(|name| name.0.as_slice() == helper_this_class)
                })
                .count();
            let is_omitted_bridge = method.item.name.raw().0.as_slice() == b"<init>"
                && method.item.access_flags & ACC_SYNTHETIC != 0
                && occurrence_count == 1
                && enum_access_constructor_marker_owner(descriptor).as_deref()
                    == Some(helper_this_class)
                && enum_proj
                    .implicit_method_indices
                    .contains(&method.item.index)
                && !enum_proj
                    .constructor_texts
                    .iter()
                    .any(|ctor| ctor.member == method.item.index);
            if !is_omitted_bridge {
                continue 'child;
            }
            expected_marker_ctors += 1;
        }
        if expected_marker_ctors >= 1 {
            allowance
                .expected_method_descriptors
                .insert(child.class.clone(), expected_marker_ctors);
            allowance
                .allowed_inner_class_owners
                .insert(child.class.clone());
            allowance
                .allowed_inner_class_owners
                .extend(enum_proj.folded_subclasses.iter().cloned());
        }
    }
    allowance
}

fn verify_helper_census_exclusivity(
    scans: &[crate::port::OwnerCensusScan],
    expectations: &HelperCensusExpectations<'_>,
) -> bool {
    let helper_clinit = PhysicalMethodId {
        owner: expectations.helper_definition.clone(),
        name: JvmBytes(b"<clinit>".to_vec()),
        descriptor: JvmBytes(b"()V".to_vec()),
    };
    let mut matched_sites: BTreeSet<ProvedTableSite> = BTreeSet::new();
    let mut observed_marker_descriptors: BTreeMap<PhysicalDefinitionId, usize> = BTreeMap::new();

    for scan in scans {
        for hit in &scan.hits {
            if !hit.exact {
                return false;
            }
            match (&hit.location, &hit.target) {
                (
                    Location::Code { method, bci },
                    CensusOwnerTarget::Symbol(SymbolRef::Field {
                        owner,
                        name,
                        descriptor,
                    }),
                ) if *method == helper_clinit
                    && matches!(
                        (hit.operation, hit.evidence_opcode),
                        (CensusOperation::PutStatic, Some(0xb3))
                            | (CensusOperation::GetStatic, Some(0xb2))
                    )
                    && hit.evidence_bci == Some(*bci)
                    && hit.consumer == Some(CensusConsumer::Field)
                    && owner.0.as_slice() == expectations.helper_this_class
                    && descriptor.0.as_slice() == b"[I"
                    && expectations.proved_fields.contains(name.0.as_slice()) => {}
                (
                    Location::ClassOffset { definition, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if definition == expectations.helper_definition
                    && hit.operation == CensusOperation::InnerClass
                    && hit.consumer == Some(CensusConsumer::InnerNest)
                    && owner.0.as_slice() == expectations.helper_this_class => {}
                (
                    Location::Code { method, bci },
                    CensusOwnerTarget::Symbol(SymbolRef::Field {
                        owner,
                        name,
                        descriptor,
                    }),
                ) if &method.owner == expectations.owner_definition
                    && hit.operation == CensusOperation::GetStatic
                    && hit.consumer == Some(CensusConsumer::Field)
                    && hit.evidence_bci == Some(*bci)
                    && hit.evidence_opcode == Some(0xb2)
                    && owner.0.as_slice() == expectations.helper_this_class
                    && descriptor.0.as_slice() == b"[I" =>
                {
                    let site = ProvedTableSite::new(method, *bci, &name.0);
                    if !expectations.proved_sites.contains(&site) {
                        return false;
                    }
                    matched_sites.insert(site);
                }
                (
                    Location::ClassOffset { definition, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if definition == expectations.owner_definition
                    && matches!(
                        hit.operation,
                        CensusOperation::InnerClass | CensusOperation::NestMembers
                    )
                    && hit.consumer == Some(CensusConsumer::InnerNest)
                    && owner.0.as_slice() == expectations.helper_this_class => {}
                (
                    Location::ClassOffset { definition, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if expectations
                    .marker_allowance
                    .expected_method_descriptors
                    .contains_key(definition)
                    && hit.operation == CensusOperation::MethodDescriptor
                    && hit.consumer == Some(CensusConsumer::Type)
                    && owner.0.as_slice() == expectations.helper_this_class =>
                {
                    *observed_marker_descriptors
                        .entry(definition.clone())
                        .or_insert(0) += 1;
                }
                (
                    Location::ClassOffset { definition, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if expectations
                    .marker_allowance
                    .allowed_inner_class_owners
                    .contains(definition)
                    && hit.operation == CensusOperation::InnerClass
                    && hit.consumer == Some(CensusConsumer::InnerNest)
                    && owner.0.as_slice() == expectations.helper_this_class => {}
                _ => return false,
            }
        }
    }

    matched_sites == *expectations.proved_sites
        && expectations
            .marker_allowance
            .expected_method_descriptors
            .iter()
            .all(|(definition, expected)| {
                observed_marker_descriptors
                    .get(definition)
                    .copied()
                    .unwrap_or(0)
                    == *expected
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_jvm::resolver::ResolvedMemberRef;
    use jarde_reader::budget::{BudgetDimension, Limits};
    use jarde_reader::classfile::class_member_facts;
    use jarde_reader::model::{
        ClassBytesId, ContainerOrigin, CoverageState, DiagnosticSeverity, Digest,
        PhysicalClassLocation, PhysicalEntryId, PhysicalVariant, Provenance, SnapshotId,
        TerminationReason,
    };
    use jarde_reader::view::PhysicalScope;

    use crate::port::{DeclarationCensusOutcome, ExternalMentionOutcome, OwnerCensusScan};

    fn archive_def(snapshot: &str, ordinal: u64, variant: PhysicalVariant) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::ArchiveEntry {
                entry: PhysicalEntryId {
                    origin: ContainerOrigin {
                        snapshot: SnapshotId(snapshot.to_owned()),
                        root_container: jarde_reader::model::ContainerId(format!(
                            "root:{snapshot}"
                        )),
                        steps: Vec::new(),
                    },
                    ordinal,
                    raw_name: jarde_reader::model::ArchiveNameBytes(
                        format!("entry-{ordinal}.class").into_bytes(),
                    ),
                },
            },
            class_bytes: ClassBytesId {
                digest: Digest(format!("d:{snapshot}:{ordinal}")),
                length: 64,
            },
            variant,
        }
    }

    fn minimal_switchmap_helper_bytes(
        helper_internal: &[u8],
        owner_internal: &[u8],
        field_name: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xCAFEBABEu32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // minor
        out.extend_from_slice(&52u16.to_be_bytes()); // major (Java 8)
        // Constant pool (11 entries -> cp_count = 12):
        // #1 Utf8 helper_internal
        // #2 Class #1
        // #3 Utf8 "java/lang/Object"
        // #4 Class #3
        // #5 Utf8 owner_internal
        // #6 Class #5
        // #7 Utf8 field_name
        // #8 Utf8 "[I"
        // #9 Utf8 "<clinit>"
        // #10 Utf8 "()V"
        // #11 Utf8 "EnclosingMethod"
        out.extend_from_slice(&12u16.to_be_bytes());
        let push_utf8 = |buf: &mut Vec<u8>, bytes: &[u8]| {
            buf.push(1);
            buf.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
            buf.extend_from_slice(bytes);
        };
        let push_class = |buf: &mut Vec<u8>, idx: u16| {
            buf.push(7);
            buf.extend_from_slice(&idx.to_be_bytes());
        };
        push_utf8(&mut out, helper_internal); // #1
        push_class(&mut out, 1); // #2
        push_utf8(&mut out, b"java/lang/Object"); // #3
        push_class(&mut out, 3); // #4
        push_utf8(&mut out, owner_internal); // #5
        push_class(&mut out, 5); // #6
        push_utf8(&mut out, field_name); // #7
        push_utf8(&mut out, b"[I"); // #8
        push_utf8(&mut out, b"<clinit>"); // #9
        push_utf8(&mut out, b"()V"); // #10
        push_utf8(&mut out, b"EnclosingMethod"); // #11

        out.extend_from_slice(&0x1020u16.to_be_bytes()); // ACC_SUPER | ACC_SYNTHETIC
        out.extend_from_slice(&2u16.to_be_bytes()); // this_class
        out.extend_from_slice(&4u16.to_be_bytes()); // super_class
        out.extend_from_slice(&0u16.to_be_bytes()); // interfaces_count

        // fields_count = 1: static final synthetic [I field_name
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0x1018u16.to_be_bytes());
        out.extend_from_slice(&7u16.to_be_bytes());
        out.extend_from_slice(&8u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());

        // methods_count = 1: static <clinit>()V (no attributes needed for header check)
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0x0008u16.to_be_bytes());
        out.extend_from_slice(&9u16.to_be_bytes());
        out.extend_from_slice(&10u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());

        // attributes_count = 1: EnclosingMethod(#6, #0)
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&11u16.to_be_bytes());
        out.extend_from_slice(&4u32.to_be_bytes());
        out.extend_from_slice(&6u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out
    }

    enum MockCensusBehavior {
        PanicIfCalled,
        BudgetError,
        StoppedScan,
    }

    struct MockCensusPort {
        behavior: MockCensusBehavior,
        calls: usize,
    }

    impl ClassScopeCensusPort for MockCensusPort {
        fn census_owner_references(
            &mut self,
            _owner: &[u8],
            budget: &mut Budget,
        ) -> Result<OwnerCensusOutcome> {
            self.calls += 1;
            match self.behavior {
                MockCensusBehavior::PanicIfCalled => {
                    panic!("census_owner_references must not be invoked on this path")
                }
                MockCensusBehavior::BudgetError => Err(Error::BudgetExceeded {
                    dimension: BudgetDimension::AnalysisSteps,
                    limit: 10,
                    consumed: 10,
                    requested: 1,
                }),
                MockCensusBehavior::StoppedScan => Ok(OwnerCensusOutcome::Scanned {
                    scans: vec![OwnerCensusScan {
                        snapshot: SnapshotId("s1".to_owned()),
                        scope: PhysicalScope::SnapshotAll,
                        hits: Vec::new(),
                        has_more: true,
                        artifact_structural_state: CoverageState::Partial,
                        unknown_candidates: 0,
                        unsupported_categories_empty: true,
                        execution: ExecutionReport::Partial {
                            reason: TerminationReason::BudgetExceeded {
                                dimension: BudgetDimension::AnalysisSteps,
                            },
                            usage: budget.usage(),
                        },
                        diagnostics: vec![Diagnostic {
                            code: "budget_exceeded".to_owned(),
                            severity: DiagnosticSeverity::Warning,
                            message: "census hit budget limit".to_owned(),
                            provenance: None,
                        }],
                    }],
                }),
            }
        }

        fn has_external_method_mentions(
            &mut self,
            _owner: &[u8],
            _method: &PhysicalMethodId,
            _provenance: Option<Provenance>,
            _budget: &mut Budget,
        ) -> ExternalMentionOutcome {
            ExternalMentionOutcome::PresentOrIncomplete
        }

        fn census_declaration_references(
            &mut self,
            _declaration: &ResolvedMemberRef,
            _consumers: &[CensusConsumer],
            _budget: &mut Budget,
        ) -> Result<DeclarationCensusOutcome> {
            unreachable!("not used by helper folding")
        }
    }

    fn funded_budget() -> Budget {
        Budget::new(Limits {
            input_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            ir_items: 1 << 20,
            analysis_steps: 1 << 20,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    fn sample_proof_and_site(
        owner: &PhysicalDefinitionId,
        helper: &PhysicalDefinitionId,
        helper_internal: &[u8],
        field_name: &[u8],
    ) -> (ClassSourceEnumSwitchProof, EnumSwitchTableSite) {
        let member = PhysicalMethodId {
            owner: owner.clone(),
            name: JvmBytes(b"describe".to_vec()),
            descriptor: JvmBytes(b"(Lp/Op;)I".to_vec()),
        };
        let proof = ClassSourceEnumSwitchProof {
            member: member.clone(),
            switch_bci: 12,
            read_bci: 11,
            table_owner: JvmBytes(helper_internal.to_vec()),
            table_name: JvmBytes(field_name.to_vec()),
            helper: Some(helper.clone()),
            enum_definition: None,
            entries: Vec::new(),
            projected: true,
            refusal: None,
        };
        let site = EnumSwitchTableSite {
            member,
            switch_bci: 12,
            read_bci: 11,
            table_owner: JvmBytes(helper_internal.to_vec()),
            table_name: JvmBytes(field_name.to_vec()),
            table_bci: 0,
        };
        (proof, site)
    }

    #[test]
    fn fast_path_and_wave_mismatch_perform_zero_reads_and_zero_census() {
        let owner = archive_def("jar-a", 1, PhysicalVariant::Base);
        let other_snapshot_helper = archive_def("jar-b", 2, PhysicalVariant::Base);
        let other_variant_helper =
            archive_def("jar-a", 2, PhysicalVariant::MultiRelease { version: 17 });
        let mut budget = funded_budget();
        let mut execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };
        let mut diagnostics = Vec::new();
        let mut census = MockCensusPort {
            behavior: MockCensusBehavior::PanicIfCalled,
            calls: 0,
        };
        let mut read_calls = 0usize;

        // 1. Empty proofs -> 0 reads, 0 census calls.
        let folded = prove_folded_enum_switch_helpers(
            FoldedEnumSwitchHelpersInput {
                owner_definition: &owner,
                owner_this_class: b"p/Outer",
                proofs: &[],
                table_sites: &[],
                folded_children: &[],
            },
            &mut census,
            |_, _| {
                read_calls += 1;
                Ok(None)
            },
            &mut execution,
            &mut diagnostics,
            &mut budget,
        )
        .expect("fast path ok");
        assert!(folded.is_empty());
        assert_eq!(read_calls, 0);
        assert_eq!(census.calls, 0);

        // 2. Snapshot / variant mismatch -> rejected before read & census.
        for bad_helper in [other_snapshot_helper, other_variant_helper] {
            let (proof, site) =
                sample_proof_and_site(&owner, &bad_helper, b"p/Outer$1", b"$SwitchMap$p$Op");
            let folded = prove_folded_enum_switch_helpers(
                FoldedEnumSwitchHelpersInput {
                    owner_definition: &owner,
                    owner_this_class: b"p/Outer",
                    proofs: &[proof],
                    table_sites: &[site],
                    folded_children: &[],
                },
                &mut census,
                |_, _| {
                    read_calls += 1;
                    Ok(None)
                },
                &mut execution,
                &mut diagnostics,
                &mut budget,
            )
            .expect("wave refusal ok");
            assert!(folded.is_empty());
            assert_eq!(read_calls, 0);
            assert_eq!(census.calls, 0);
        }
    }

    #[test]
    fn census_budget_stops_propagate_without_being_swallowed() {
        let owner = archive_def("jar-a", 1, PhysicalVariant::Base);
        let helper = archive_def("jar-a", 2, PhysicalVariant::Base);
        let helper_bytes =
            minimal_switchmap_helper_bytes(b"p/Outer$1", b"p/Outer", b"$SwitchMap$p$Op");
        let mut setup_budget = funded_budget();
        let helper_facts =
            class_member_facts(&helper_bytes, &mut setup_budget).expect("valid helper classfile");
        let (proof, site) =
            sample_proof_and_site(&owner, &helper, b"p/Outer$1", b"$SwitchMap$p$Op");

        // 1. Direct Err(BudgetExceeded) from census port propagates as Err.
        let mut budget = funded_budget();
        let mut execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };
        let mut diagnostics = Vec::new();
        let mut err_census = MockCensusPort {
            behavior: MockCensusBehavior::BudgetError,
            calls: 0,
        };
        let err = prove_folded_enum_switch_helpers(
            FoldedEnumSwitchHelpersInput {
                owner_definition: &owner,
                owner_this_class: b"p/Outer",
                proofs: std::slice::from_ref(&proof),
                table_sites: std::slice::from_ref(&site),
                folded_children: &[],
            },
            &mut err_census,
            |_, _| Ok(Some((helper_bytes.clone(), helper_facts.clone()))),
            &mut execution,
            &mut diagnostics,
            &mut budget,
        )
        .expect_err("direct budget error must propagate");
        assert!(matches!(err, Error::BudgetExceeded { .. }));
        assert_eq!(err_census.calls, 1);

        // 2. Request-ending OwnerCensusScan merges into execution and preserves diagnostics.
        let mut scan_census = MockCensusPort {
            behavior: MockCensusBehavior::StoppedScan,
            calls: 0,
        };
        let folded = prove_folded_enum_switch_helpers(
            FoldedEnumSwitchHelpersInput {
                owner_definition: &owner,
                owner_this_class: b"p/Outer",
                proofs: std::slice::from_ref(&proof),
                table_sites: std::slice::from_ref(&site),
                folded_children: &[],
            },
            &mut scan_census,
            |_, _| Ok(Some((helper_bytes.clone(), helper_facts.clone()))),
            &mut execution,
            &mut diagnostics,
            &mut budget,
        )
        .expect("scan stop merges cleanly into execution");
        assert!(folded.is_empty());
        assert_eq!(scan_census.calls, 1);
        assert!(ends_the_request(&execution));
        assert!(diagnostics.iter().any(|d| d.code == "budget_exceeded"));
    }
}
