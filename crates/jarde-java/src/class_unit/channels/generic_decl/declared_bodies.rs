//! S2b class/field/method declared-generic staging, body projection, field-receiver attachment,
//! published writer-parameter collection, and class-header parent proofs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::Quality;
use jarde_jvm::method_ir::parameter_positions;
use jarde_jvm::resolver::{ResolutionReport, ResolutionState, ResolvedMemberRef};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    ClassMemberFacts, CpEntryFacts, DescriptorKind, MemberHeader, attribute_facts, descriptor_facts,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{ExecutionReport, PhysicalDefinitionId, PhysicalMethodId, SymbolRef};

use crate::class_unit::channels::generic_decl::{
    DeclaredClassGenericContext, class_scope_field_dependencies, spell_declared_method_declaration,
};
use crate::class_unit::channels::nested_family::prove_nested_member_position;
use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, CompositionContract, Dependency, Edit, Placement,
    ProjectionKind, RelatedUses, Slot, UseDisposition, UseScope, UseSite, class_definition_origin,
    field_anchor, method_signature_origin,
};
use crate::class_unit::source_model::{
    ClassHeaderParentProof, ClassSourceAssemblyContext, ClassSourceBodySegment,
    ClassSourceDeclaration, ClassSourceField, ClassSourceMethod, ClassSourceOutcome,
    GenericCallProjectionState, GenericDeclarationNode, MemberFamilyPhysicalAnchor,
    SameClassFieldReceiverSource, SameClassFieldUse, SameClassFieldWriteSource,
    SameClassPublishedMethodParameters, SameClassUseFacts, declared_member_attributes,
    declares_signature, field_member_text,
};
use crate::class_unit::{
    ClassGenericHeader, GenericMethodBodyProofs, GenericSignatureDispositions, code_shell,
    java8_class_path_runtime, merge_execution,
};
use crate::declaration::{class_declaration_with_types, field_declaration_with_type};
use crate::facts::{ACC_ANNOTATION, ACC_INTERFACE};
use crate::generic_source_proof::{
    DeclaredComponentBody, DeclaredComponentBodyState, DeclaredComponentField,
    DeclaredComponentHeader, DeclaredComponentMethod, MemberUseScan,
    class_signature_source_header_is_eligible, declared_body_uses_header,
    prove_declared_generic_components, prove_selected_direct_generic_superclass,
    prove_selected_header_interface,
};
use crate::names::written_name;
use crate::pass::SourceTarget;
use crate::report::{
    ClassSourceCandidates, ClassSourceFieldReceiverSource, ClassSourceMethodAst,
    class_source_declared_types, class_source_method_formal_names,
    emit_class_source_method_artifact,
};
use crate::source_proof::{
    DependencyResult, RecoveryHeaders, ReferenceClassHeader, enum_projection_stop_error,
};

/// Narrow first-pass ledger interface allowing generic channels to inspect already-written slots
/// and submit atomic [`CandidatePlan`] commits without naming root-crate ledger wrappers.
pub trait GenericPlanCommitter {
    fn plan(&self) -> &ClassModificationPlan;
    fn commit(&mut self, definition: &PhysicalDefinitionId, candidate: CandidatePlan<()>) -> bool;
}

/// Staged class-header declared-generic candidate awaiting atomic component commit.
pub type StagedClassHeaderCandidate = (
    ClassSourceDeclaration,
    ClassGenericHeader,
    ReferenceClassHeader,
    Vec<usize>,
);

/// Staged declared-generic method body awaiting atomic component commit.
pub struct StagedDeclaredMethod {
    pub state: GenericCallProjectionState,
    pub body: String,
    pub segments: Vec<ClassSourceBodySegment>,
    pub changes_signature: bool,
}

/// Staged declared-generic field awaiting atomic component commit.
pub struct StagedDeclaredField {
    pub field: ClassSourceField,
    pub uses_header: bool,
}

/// Attach same-run emitted field receiver sources and disable receiver sidecars for presented
/// write-accessor setters onto `field_uses`.
pub fn attach_same_class_field_receivers(
    accumulated_candidates: &ClassSourceCandidates,
    field_uses: &mut [SameClassFieldUse],
    budget: &mut Budget,
) -> Result<()> {
    let field_receiver_sites = accumulated_candidates
        .field_receivers
        .as_deref()
        .unwrap_or(&[]);
    let field_write_accessors = accumulated_candidates
        .field_write_accessors
        .as_deref()
        .unwrap_or(&[]);
    let mut receiver_by_site = HashMap::new();
    for receiver in field_receiver_sites {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        budget.charge(CountedBudgetDimension::IrItems, 1)?;
        let key = (
            receiver.method.clone(),
            receiver.bci,
            receiver.owner.clone(),
            receiver.name.clone(),
            receiver.descriptor.clone(),
        );
        if receiver_by_site
            .insert(key, Some(receiver.source.clone()))
            .is_some()
        {
            let key = (
                receiver.method.clone(),
                receiver.bci,
                receiver.owner.clone(),
                receiver.name.clone(),
                receiver.descriptor.clone(),
            );
            receiver_by_site.insert(key, None);
        }
    }
    let mut field_write_accessor_sites = HashSet::new();
    for accessor in field_write_accessors {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        budget.charge(CountedBudgetDimension::IrItems, 1)?;
        field_write_accessor_sites.insert((
            accessor.callee.clone(),
            accessor.owner.clone(),
            accessor.name.clone(),
            accessor.descriptor.clone(),
        ));
    }
    for use_site in field_uses {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        budget.charge(CountedBudgetDimension::IrItems, 1)?;
        if use_site.opcode == 0xb5 {
            let key = (
                use_site.physical_method.clone(),
                use_site.bci,
                use_site.owner.clone(),
                use_site.name.clone(),
                use_site.descriptor.clone(),
            );
            if let Some(Some(source)) = receiver_by_site.get(&key) {
                use_site.receiver_source = match source {
                    ClassSourceFieldReceiverSource::This => {
                        Some(SameClassFieldReceiverSource::This)
                    }
                    ClassSourceFieldReceiverSource::Parameter { slot } => {
                        Some(SameClassFieldReceiverSource::Parameter { slot: *slot })
                    }
                    ClassSourceFieldReceiverSource::RawLocal { .. } => {
                        Some(SameClassFieldReceiverSource::RawLocal)
                    }
                };
            }
        }
        // A presented setter call emits its caller's receiver expression. The setter's physical
        // formal is therefore not the source-level receiver that selected this field, so only this
        // closed sidecar is disabled and the old proof remains in use.
        if field_write_accessor_sites.contains(&(
            use_site.physical_method.clone(),
            use_site.owner.clone(),
            use_site.name.clone(),
            use_site.descriptor.clone(),
        )) {
            use_site.receiver_source = None;
        }
    }
    Ok(())
}

/// Stage the class header and eligible fields in the declared-generic arena before atomic commit.
///
/// The class's already admitted header is read, never re-derived: a class whose own Signature this
/// request already published needs no second one, and the header this stage projects beside its
/// declaration is handed back with it so both are published together.
pub type StagedDeclaredClassTypes = (
    Option<StagedClassHeaderCandidate>,
    Vec<(usize, StagedDeclaredField)>,
);

/// Borrowed class-level facts for staging declared generic class and field types.
pub struct DeclaredClassTypesInput<'a> {
    pub class_facts: &'a ClassMemberFacts,
    pub class_bytes: &'a [u8],
    pub definition: &'a PhysicalDefinitionId,
    pub declaration: &'a ClassSourceDeclaration,
    pub admitted_header: Option<&'a ClassGenericHeader>,
    pub nesting: &'a ClassSourceAssemblyContext,
    pub fields: &'a [ClassSourceField],
    pub pool: &'a [CpEntryFacts],
}

pub fn stage_declared_class_types<H: RecoveryHeaders>(
    input: DeclaredClassTypesInput<'_>,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<StagedDeclaredClassTypes, H::Error> {
    let DeclaredClassTypesInput {
        class_facts,
        class_bytes,
        definition,
        declaration,
        admitted_header,
        nesting,
        fields,
        pool,
    } = input;
    let needs_header = admitted_header.is_none()
        && class_facts
            .attributes
            .iter()
            .any(|attribute| attribute.name.raw().0 == b"Signature");
    if !needs_header
        && !fields
            .iter()
            .zip(&class_facts.fields)
            .any(|(field, header)| !field.generic_signature_projected && declares_signature(header))
    {
        return Ok((None, Vec::new()));
    }
    let owner = class_facts.this_class.raw().clone();
    let initiating = headers.caller_loader().clone();
    // The current class is selected through the same port, inside the closure this staging
    // projects in: its defining loader, physical definition and Signature bundle are the ones the
    // request already holds, so no second resolution and no repeated Signature parse start here.
    let header = match headers.selected_generic_from(&initiating, &owner.0, budget)? {
        DependencyResult::Found(header) if &header.definition == definition => header,
        DependencyResult::Found(_)
        | DependencyResult::Missing
        | DependencyResult::Ambiguous
        | DependencyResult::Unknown => return Ok((None, Vec::new())),
    };
    let actual = ResolvedMemberRef {
        loader: header.loader.clone(),
        definition: header.definition.clone(),
        member: SymbolRef::Class { owner },
    };
    let DependencyResult::Found(mut generic_ctx) =
        DeclaredClassGenericContext::open(&actual, &header, headers, budget)?
    else {
        return Ok((None, Vec::new()));
    };
    let mut class_candidate = None;
    if needs_header
        && matches!(
            class_signature_source_header_is_eligible(
                &declaration.name,
                class_facts.access_flags,
                &class_facts.attributes,
                false
            ),
            Ok(true)
        )
        && (!declaration.name.contains('$')
            || prove_nested_member_position(
                &class_facts.this_class.raw().0,
                class_facts.access_flags,
                nesting,
                budget,
            )?)
        && let (Some(physical_super), Some((signature, proof))) = (
            class_facts.super_class.as_ref(),
            header
                .generic_signatures
                .as_ref()
                .and_then(|signatures| signatures.class.as_ref()),
        )
        && let Some((text, parameters)) = generic_ctx.spell_class_declaration(
            &declaration.name,
            &class_facts.this_class,
            class_facts.access_flags,
            physical_super,
            &class_facts.interfaces,
            budget,
        )?
        && let DependencyResult::Found(parent) =
            headers.selected_generic_from(&actual.loader, &physical_super.raw().0, budget)?
    {
        let mut projected = declaration.clone();
        projected.declaration = text;
        projected.generic_refusal = None;
        let shells: Vec<_> = class_facts
            .attributes
            .iter()
            .filter(|attribute| attribute.name.raw().0 == b"Signature")
            .cloned()
            .collect();
        projected.generic_signature =
            attribute_facts(class_bytes, &shells, pool, budget)?.signature;
        // `any` already requires an argument-bearing segment, and a parsed class
        // type always starts with one, so every accepted interface contributes
        // exactly one argument-bearing header path.
        let header_interface_argument_count = signature
            .interfaces
            .iter()
            .filter(|interface| {
                interface
                    .segments
                    .iter()
                    .any(|segment| !segment.arguments.is_empty())
            })
            .count() as u64;
        budget.charge(
            CountedBudgetDimension::IrItems,
            1 + header_interface_argument_count + proof.type_parameters.len() as u64,
        )?;
        budget.charge(
            CountedBudgetDimension::OutputBytes,
            projected.declaration.len() as u64
                + parameters.as_ref().map_or(0, |parameters| parameters.len()) as u64,
        )?;
        if let Some(field_dependencies) = class_scope_field_dependencies(&header, budget)? {
            class_candidate = Some((
                projected,
                ClassGenericHeader {
                    scope: proof.clone(),
                    type_parameters: parameters,
                },
                parent,
                field_dependencies,
            ));
        }
    }
    let mut eligible_fields = Vec::new();
    for (index, (field, physical)) in fields.iter().zip(&class_facts.fields).enumerate() {
        budget.poll()?;
        if field.generic_signature_projected
            || !declares_signature(physical)
            || !field.type_annotations.attributes.is_empty()
            || !field.type_annotations.refusals.is_empty()
            || !field.annotations.refusals.is_empty()
            || physical
                .attributes
                .iter()
                .any(|attribute| attribute.name.raw().0 == b"ConstantValue")
            || written_name(&physical.name.raw().0).1
        {
            continue;
        }
        eligible_fields.push(index);
    }
    let proved_fields =
        generic_ctx.bind_and_prove_fields(&header, &eligible_fields, headers, budget)?;
    let mut staged = Vec::new();
    for proved in proved_fields {
        let index = proved.index;
        let uses_header = proved.uses_class_header;
        if needs_header && class_candidate.is_none() && uses_header {
            continue;
        }
        let ty = proved.spelling;
        let mut field = fields[index].clone();
        field.declaration = Some(field_declaration_with_type(
            &field.item.name,
            field.item.access_flags,
            &ty,
            None,
        ));
        field.generic_signature_projected = true;
        field.markers.push(
            "// jarde: declared field type and physical consumers committed together".to_owned(),
        );
        let text = field_member_text(
            &field,
            field
                .declaration
                .as_deref()
                .expect("staged field declaration"),
        );
        budget.charge(
            CountedBudgetDimension::IrItems,
            1 + field.markers.len() as u64,
        )?;
        budget.charge(CountedBudgetDimension::OutputBytes, text.len() as u64)?;
        staged.push((index, StagedDeclaredField { field, uses_header }));
    }
    Ok((class_candidate, staged))
}

struct DeclaredGenericCommit<'a> {
    definition: &'a PhysicalDefinitionId,
    nodes: &'a [GenericDeclarationNode],
    proved_sites: &'a [(usize, u32)],
    writes_header: bool,
    methods: &'a [ClassSourceMethod],
    fields: &'a [ClassSourceField],
    staged_methods: &'a BTreeMap<usize, StagedDeclaredMethod>,
    staged_fields: &'a BTreeMap<usize, StagedDeclaredField>,
}

fn commit_declared_generic_types<C: GenericPlanCommitter>(
    committer: &mut C,
    commit: DeclaredGenericCommit<'_>,
    budget: &mut Budget,
) -> Result<bool> {
    let DeclaredGenericCommit {
        definition,
        nodes,
        proved_sites,
        writes_header,
        methods,
        fields,
        staged_methods,
        staged_fields,
    } = commit;
    use GenericDeclarationNode::{ClassHeader, Field, Method};
    use MemberFamilyPhysicalAnchor as Anchor;

    let mut edits = Vec::new();
    let mut sites = Vec::new();
    for node in nodes {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let anchor = match *node {
            ClassHeader if writes_header => {
                edits.push(Edit::Write {
                    slot: Slot::ClassHeader(definition.clone()),
                    payload: (),
                    compose: None,
                    origins: vec![class_definition_origin(definition)],
                });
                Anchor::ClassDefinition {
                    definition: definition.clone(),
                }
            }
            Field(index) if staged_fields.contains_key(&index) => {
                let field = &fields[index];
                edits.push(Edit::Write {
                    slot: Slot::FieldDeclaration {
                        id: field.item.identity.clone(),
                        index: field.item.index,
                    },
                    payload: (),
                    compose: None,
                    origins: vec![field_anchor(&field.item.identity, field.item.index)],
                });
                Anchor::Field {
                    field: field.item.identity.clone(),
                    index: field.item.index,
                }
            }
            Method(index) => {
                let Some(staged) = staged_methods.get(&index) else {
                    continue;
                };
                let method = &methods[index];
                let origins = vec![method_signature_origin(&method.item.identity)];
                if staged.changes_signature {
                    edits.push(Edit::Write {
                        slot: Slot::MethodDeclaration {
                            id: method.item.identity.clone(),
                            index: method.item.index,
                        },
                        payload: (),
                        compose: None,
                        origins: origins.clone(),
                    });
                }
                edits.push(Edit::Write {
                    slot: Slot::MethodBody {
                        id: method.item.identity.clone(),
                        index: method.item.index,
                    },
                    payload: (),
                    compose: committer
                        .plan()
                        .method_body_written(&method.item.identity)
                        .then_some(CompositionContract::DeclaredBodyOverDeclaration),
                    origins,
                });
                Anchor::MethodSignature {
                    method: method.item.identity.clone(),
                }
            }
            _ => continue,
        };
        sites.push(UseSite::MetadataRef {
            owner: definition.clone(),
            anchor: Box::new(anchor),
            disposition: UseDisposition::Rewritten,
        });
    }
    if edits.is_empty() {
        return Ok(true);
    }
    let mut dependencies = Vec::new();
    let mut unchanged_callers = BTreeSet::new();
    for &(caller, bci) in proved_sites {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let method = &methods[caller];
        let disposition = if staged_methods.contains_key(&caller) {
            UseDisposition::Rewritten
        } else {
            if unchanged_callers.insert(caller) {
                let slot = Slot::MethodBody {
                    id: method.item.identity.clone(),
                    index: method.item.index,
                };
                dependencies.push(Dependency::SourceDeclarationVisible(
                    slot.owner_declaration(),
                ));
                dependencies.push(Dependency::SourceSpellingPreserved(slot));
            }
            UseDisposition::VerifiedUnchanged
        };
        sites.push(UseSite::MethodPoint {
            caller: method.item.identity.clone(),
            bci,
            disposition,
        });
    }
    let Edit::Write { slot, .. } = &edits[0] else {
        unreachable!("declared components only write slots");
    };
    let primary = slot.owner_declaration();
    budget.poll()?;
    Ok(committer.commit(
        definition,
        CandidatePlan {
            channel: ProjectionKind::DeclaredGenericTypes,
            primary,
            uses: RelatedUses::Closed {
                scope: UseScope::CurrentClass(definition.clone()),
                sites,
            },
            effects: Vec::new(),
            dependencies,
            edits,
            placement: Placement::MemberSlots,
            require_closed_uses: true,
        },
    ))
}

/// One retained method candidate eligible for declared-generic body projection.
pub type DeclaredMethodCandidate = (
    PhysicalMethodId,
    ClassSourceMethodAst,
    GenericCallProjectionState,
);

/// Staged member emission entry written out by declared-generic body projection.
pub type DeclaredBodyStagedEmission = (u64, String, Vec<String>, Vec<ClassSourceBodySegment>);

/// Immutable class-level facts for committing a declared-generic method body cohort.
pub struct DeclaredBodiesClassInput<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub class: &'a ClassMemberFacts,
    pub scans: &'a [MemberUseScan],
    pub proved_direct_super_inits: &'a HashMap<PhysicalMethodId, Vec<u32>>,
    pub class_signature_present: bool,
    pub bytes: &'a [u8],
    pub pool: &'a [CpEntryFacts],
    pub source_target: SourceTarget,
}

/// Owned staged candidates evaluated as one declared-generic cohort.
pub struct DeclaredBodiesCandidates {
    pub header_candidate: Option<StagedClassHeaderCandidate>,
    pub field_candidates: Vec<(usize, StagedDeclaredField)>,
    pub candidates: Vec<DeclaredMethodCandidate>,
}

/// Mutable class-source records updated as declared-generic components commit.
pub struct DeclaredBodiesMutState<'a> {
    pub class_declaration: &'a mut ClassSourceDeclaration,
    pub class_generic_header: &'a mut Option<ClassGenericHeader>,
    pub methods: &'a mut [ClassSourceMethod],
    pub body_proofs: &'a mut GenericMethodBodyProofs,
    pub dispositions: &'a mut GenericSignatureDispositions,
    pub fields: &'a mut [ClassSourceField],
    pub staged_texts: &'a mut Vec<(u64, String)>,
    pub staged_emissions: &'a mut Vec<DeclaredBodyStagedEmission>,
}

/// Commit the finite declared-type cohort only after its source declarations and all own-class
/// consumers close. Programs and descriptor snapshots were retained by the original member runs.
pub fn project_declared_method_bodies<C: GenericPlanCommitter>(
    committer: &mut C,
    input: DeclaredBodiesClassInput<'_>,
    staged: DeclaredBodiesCandidates,
    state: DeclaredBodiesMutState<'_>,
    budget: &mut Budget,
) -> Result<()> {
    let DeclaredBodiesClassInput {
        definition,
        class,
        scans,
        proved_direct_super_inits,
        class_signature_present,
        bytes,
        pool,
        source_target,
    } = input;
    let DeclaredBodiesCandidates {
        mut header_candidate,
        field_candidates,
        candidates,
    } = staged;
    let DeclaredBodiesMutState {
        class_declaration,
        class_generic_header,
        methods,
        body_proofs,
        dispositions,
        fields,
        staged_texts,
        staged_emissions,
    } = state;
    use GenericDeclarationNode::{ClassHeader, Field, Method};

    // The earlier direct-superclass projection admits no interfaces. Keep its erasure
    // fallback local to that path, since interface arguments can own earlier bridge claims.
    // It rewrites the declaration line and its refusal only: the retained type-parameter text
    // and erasure scope stay the ones the admitted header already published.
    let raw_parent_fallback = (class_generic_header.is_some() && class.interfaces.is_empty())
        .then(|| {
            class_declaration_with_types(
                &class_declaration.name,
                &class.this_class,
                class.access_flags,
                class.super_class.as_ref(),
                &class.interfaces,
                class_generic_header
                    .as_ref()
                    .and_then(|header| header.type_parameters.as_deref()),
                None,
                None,
            )
        })
        .flatten()
        .filter(|raw| *raw != class_declaration.declaration);
    if candidates.is_empty()
        && field_candidates.is_empty()
        && header_candidate.is_none()
        && raw_parent_fallback.is_none()
    {
        return Ok(());
    }
    let mut scans_by_method = HashMap::new();
    for scan in scans {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if let Some(identity) = &scan.member {
            scans_by_method.insert(identity, scan);
        }
    }
    let inventory_complete = class.methods.len() == methods.len()
        && class
            .methods
            .iter()
            .zip(methods.iter())
            .all(|(header, method)| {
                code_shell(header).is_none()
                    || scans_by_method
                        .get(&method.item.identity)
                        .is_some_and(|scan| scan.complete)
            })
        && (scans.iter().any(|scan| scan.bootstrap_captured)
            || !class
                .methods
                .iter()
                .any(|header| code_shell(header).is_some()));
    let header_unavailable =
        class_signature_present && class_generic_header.is_none() && header_candidate.is_none();
    let tracks_header =
        header_unavailable || header_candidate.is_some() || raw_parent_fallback.is_some();
    let own_fields = if tracks_header {
        class
            .fields
            .iter()
            .map(|field| {
                (
                    field.name.raw().0.as_slice(),
                    field.descriptor.raw().0.as_slice(),
                )
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mut staged_fields: BTreeMap<_, _> = field_candidates.into_iter().collect();
    let mut staged_methods = BTreeMap::new();
    let mut retained = BTreeMap::new();
    let mut unchanged_replay = BTreeSet::new();
    for (identity, ast, mut state) in candidates {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, methods.len() as u64)?;
        let Some(index) = methods
            .iter()
            .position(|method| method.item.identity == identity)
        else {
            continue;
        };
        let uses_header = tracks_header
            && declared_body_uses_header(
                &ast,
                &class.this_class.raw().0,
                &own_fields,
                scans_by_method
                    .get(&identity)
                    .map_or(&[][..], |scan| &scan.field_uses),
                budget,
            )?;
        retained.insert(index, (ast, uses_header));
        let ast = &retained[&index].0;
        let method = &methods[index];
        if (header_unavailable && uses_header)
            || staged_texts
                .iter()
                .any(|(member, _)| *member == method.item.index)
            || (method.item.identity.name.0 == b"<init>"
                && header_candidate.is_none()
                && raw_parent_fallback.is_none())
            || method.item.identity.name.0 == b"<clinit>"
            || !method.parameter_annotations.attributes.is_empty()
            || !method.parameter_annotations.refusals.is_empty()
            || !method.type_annotations.attributes.is_empty()
            || !method.type_annotations.refusals.is_empty()
            || !method.annotations.refusals.is_empty()
        {
            continue;
        }
        let Some(types) = class_source_declared_types(ast) else {
            continue;
        };
        if types
            .declaration
            .as_ref()
            .is_none_or(|declaration| declaration.definition != identity.owner)
        {
            continue;
        }
        let signature = types.method_signature.is_some();
        if method.item.identity.name.0 == b"<init>"
            && signature
            && class.access_flags & (ACC_INTERFACE | ACC_ANNOTATION | 0x4000) != 0
        {
            continue;
        }
        let declaration = if signature {
            let Some(formals) = class_source_method_formal_names(ast, budget).map_err(|stop| {
                enum_projection_stop_error(
                    stop,
                    "declared method formals",
                    "declared_method_formals_stopped",
                )
            })?
            else {
                continue;
            };
            let attributes =
                declared_member_attributes(bytes, &class.methods[index], pool, budget)?;
            let Some(declaration) = spell_declared_method_declaration(
                types,
                &formals
                    .into_iter()
                    .map(|formal| (formal.slot, formal.name))
                    .collect::<Vec<_>>(),
                &identity.name.0,
                method.item.access_flags,
                &attributes.throws,
                budget,
            )?
            else {
                continue;
            };
            declaration
        } else {
            let Some(declaration) = state.declaration.clone() else {
                continue;
            };
            declaration
        };
        // Reuse only an unchanged physical body or an exactly replayed declaration-only overlay.
        // Previously committed body projections keep ownership of their text.
        if !method.matches_declared_projection_input(
            dispositions.of(&method.item.identity, method.item.index),
            body_proofs.of(&method.item.identity, method.item.index),
            budget,
        )? {
            continue;
        }
        let (body, map) =
            emit_class_source_method_artifact(ast, method.item.access_flags, source_target, budget)
                .map_err(|stop| {
                    enum_projection_stop_error(
                        stop,
                        "declared method body",
                        "declared_method_body_stopped",
                    )
                })?;
        if header_candidate.is_none()
            && staged_fields.is_empty()
            && method.declaration.as_ref() == Some(&declaration)
            && method.matches_current_text(&body)
        {
            unchanged_replay.insert(index);
            continue;
        }
        let changes_signature = method.declaration.as_ref() != Some(&declaration);
        if !state.project_declared_body(method, declaration, &body, signature, budget)? {
            continue;
        }
        budget.charge(CountedBudgetDimension::AnalysisSteps, map.len() as u64)?;
        budget.charge(CountedBudgetDimension::IrItems, map.len() as u64 + 1)?;
        let mut segments = Vec::with_capacity(map.len());
        for segment in map.segments() {
            budget.poll()?;
            if segment.origin().primary().method() != Some(&method.item.identity) {
                continue;
            }
            budget.charge(
                CountedBudgetDimension::IrItems,
                segment.origin().derived().len() as u64 + 1,
            )?;
            segments.push(ClassSourceBodySegment {
                start: segment.start() as u64,
                end: segment.end() as u64,
                bcis: segment.origin().bcis().into_iter().collect(),
            });
        }
        budget.charge(CountedBudgetDimension::OutputBytes, state.text.len() as u64)?;
        staged_methods.insert(
            index,
            StagedDeclaredMethod {
                state,
                body,
                segments,
                changes_signature,
            },
        );
    }

    if staged_methods.is_empty()
        && staged_fields.is_empty()
        && header_candidate.is_none()
        && raw_parent_fallback.is_none()
    {
        return Ok(());
    }
    let header = if let Some((_, _, parent, scope_fields)) = &header_candidate {
        DeclaredComponentHeader::Proposed {
            parent,
            scope_fields,
        }
    } else if raw_parent_fallback.is_some() {
        DeclaredComponentHeader::PublishedWithGenericParents
    } else if header_unavailable {
        DeclaredComponentHeader::Unavailable
    } else {
        DeclaredComponentHeader::Unchanged
    };
    let method_proofs = methods
        .iter()
        .enumerate()
        .map(|(index, method)| {
            let direct_super_ok = matches!(
                &method.outcome,
                ClassSourceOutcome::Recovered { report, analysis }
                    if matches!(&report.execution, ExecutionReport::Complete { .. })
                        && matches!(&analysis.execution, ExecutionReport::Complete { .. })
                        && report.quality == Quality::Structured
                        && report.fallbacks.is_empty()
            );
            let proved_direct_super_inits = if direct_super_ok {
                proved_direct_super_inits
                    .get(&method.item.identity)
                    .map_or(&[][..], Vec::as_slice)
            } else {
                &[]
            };
            DeclaredComponentMethod {
                identity: &method.item.identity,
                published_signature: dispositions
                    .of(&method.item.identity, method.item.index)
                    .is_projected(),
                body: retained.get(&index).map(|(ast, uses_header)| {
                    let state = if let Some(draft) = staged_methods.get(&index) {
                        DeclaredComponentBodyState::Replayed {
                            changes_signature: draft.changes_signature,
                        }
                    } else if unchanged_replay.contains(&index) {
                        DeclaredComponentBodyState::Replayed {
                            changes_signature: false,
                        }
                    } else {
                        DeclaredComponentBodyState::Erased
                    };
                    DeclaredComponentBody {
                        ast,
                        uses_header: *uses_header,
                        state,
                    }
                }),
                uses: scans_by_method
                    .get(&method.item.identity)
                    .map(|scan| SameClassUseFacts {
                        complete: scan.complete,
                        invokes: &scan.invokes,
                        field_uses: &scan.field_uses,
                        member_refs: &scan.member_refs,
                    }),
                proved_direct_super_inits,
            }
        })
        .collect::<Vec<_>>();
    let field_proofs = fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            if let Some(staged) = staged_fields.get(&index) {
                DeclaredComponentField::Staged {
                    uses_header: staged.uses_header,
                }
            } else if field.generic_signature_projected {
                DeclaredComponentField::Published
            } else {
                DeclaredComponentField::Physical
            }
        })
        .collect::<Vec<_>>();
    let proved = prove_declared_generic_components(
        class,
        header,
        &method_proofs,
        &field_proofs,
        inventory_complete,
        budget,
    )?;

    // All body text and maps were prepared before the first ledger commit. A stop here can
    // preserve a committed prefix, with each receipt still paired with its complete emission.
    budget.charge(CountedBudgetDimension::IrItems, staged_methods.len() as u64)?;
    staged_texts.reserve(staged_methods.len());
    staged_emissions.reserve(staged_methods.len());
    for component in proved.components {
        budget.poll()?;
        let includes_header = component.nodes.contains(&ClassHeader);
        let accepted = if let Some(sites) = component.sites {
            commit_declared_generic_types(
                committer,
                DeclaredGenericCommit {
                    definition,
                    nodes: &component.nodes,
                    proved_sites: &sites,
                    writes_header: includes_header && header_candidate.is_some(),
                    methods,
                    fields,
                    staged_methods: &staged_methods,
                    staged_fields: &staged_fields,
                },
                budget,
            )?
        } else {
            false
        };
        if !accepted {
            if includes_header
                && proved.erase_published_parents_on_header_refusal
                && let Some(raw) = raw_parent_fallback.as_ref()
                && commit_declared_generic_types(
                    committer,
                    DeclaredGenericCommit {
                        definition,
                        nodes: &[ClassHeader],
                        proved_sites: &[],
                        writes_header: true,
                        methods,
                        fields,
                        staged_methods: &staged_methods,
                        staged_fields: &staged_fields,
                    },
                    budget,
                )?
            {
                class_declaration.declaration.clone_from(raw);
                class_declaration.generic_refusal = Some(
                    "projection rolled back: the refused inherited consumers need the raw parent erasure"
                        .to_owned(),
                );
            }
            continue;
        }
        for node in component.nodes {
            match node {
                ClassHeader => {
                    if let Some((header, staged_header, _, _)) = header_candidate.take() {
                        *class_declaration = header;
                        *class_generic_header = Some(staged_header);
                    }
                }
                Field(index) => {
                    if let Some(staged) = staged_fields.remove(&index) {
                        fields[index] = staged.field;
                    }
                }
                Method(index) => {
                    if let Some(staged) = staged_methods.remove(&index) {
                        let member = methods[index].item.index;
                        staged_texts.push((member, staged.state.text.clone()));
                        staged_emissions.push((member, staged.body, Vec::new(), staged.segments));
                        methods[index].commit_generic_call_projection_state(
                            staged.state,
                            body_proofs,
                            dispositions,
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// Retain each writer method's source parameter list once, after deferred method projections have
/// settled. A refused or absent method `Signature` contributes only descriptor parameters.
pub fn same_class_published_method_parameters(
    methods: &[ClassSourceMethod],
    dispositions: &GenericSignatureDispositions,
    headers: &[MemberHeader],
    field_uses: &[SameClassFieldUse],
    bytes: &[u8],
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<Vec<SameClassPublishedMethodParameters>> {
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(field_uses.len()).unwrap_or(u64::MAX),
    )?;
    let mut required = HashSet::<PhysicalMethodId>::new();
    for use_site in field_uses {
        budget.poll()?;
        if let Some(SameClassFieldWriteSource::Parameter { method, .. }) =
            use_site.write_source.as_ref()
        {
            required.insert(method.clone());
        }
        if let Some(SameClassFieldReceiverSource::Parameter { .. }) =
            use_site.receiver_source.as_ref()
        {
            required.insert(use_site.physical_method.clone());
        }
    }
    let mut result = Vec::with_capacity(required.len());
    for (index, (header, method)) in headers.iter().zip(methods).enumerate() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if !required.contains(&method.item.identity) {
            continue;
        }
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let descriptor = header.descriptor.raw().0.as_slice();
        let descriptor_facts = descriptor_facts(descriptor, DescriptorKind::Method)?;
        let slots = parameter_positions(&descriptor_facts, header.access_flags & 0x0008 != 0)
            .ok_or_else(|| {
                Error::unsupported(
                    "field_generic_write_parameter_unproved",
                    "writer method parameter slots are not representable",
                )
            })?;
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(slots.len()).unwrap_or(u64::MAX),
        )?;
        let mut descriptor_parameters = Vec::with_capacity(descriptor_facts.parameters().len());
        for component in descriptor_facts.parameters() {
            budget.poll()?;
            let span = component.span();
            let start = usize::try_from(span.start).unwrap_or(usize::MAX);
            let end = start.saturating_add(usize::try_from(span.length).unwrap_or(usize::MAX));
            let Some(raw) = descriptor.get(start..end) else {
                return Err(Error::unsupported(
                    "field_generic_write_parameter_unproved",
                    "writer parameter descriptor span is outside its physical descriptor",
                ));
            };
            descriptor_parameters.push(raw.to_vec());
        }
        let generic_signature = if dispositions
            .of(&method.item.identity, method.item.index)
            .is_projected()
        {
            let shells: Vec<_> = header
                .attributes
                .iter()
                .filter(|attribute| attribute.name.raw().0 == b"Signature")
                .cloned()
                .collect();
            if shells.len() != 1 {
                return Err(Error::unsupported(
                    "field_generic_write_parameter_unproved",
                    "a published generic writer does not have one physical Signature attribute",
                ));
            }
            let facts = attribute_facts(bytes, &shells, pool, budget)?;
            let raw = facts.signature.as_ref().ok_or_else(|| {
                Error::invalid_input(
                    "jvm_signature_missing",
                    "published writer Signature did not resolve",
                )
            })?;
            Some(jarde_reader::signature::parse_method_signature(
                &raw.0, budget,
            )?)
        } else {
            None
        };
        let generic_parameters = if let Some(signature) = generic_signature.as_ref() {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(signature.parameters.len()).unwrap_or(u64::MAX),
            )?;
            let mut parameters = Vec::with_capacity(signature.parameters.len());
            for parameter in &signature.parameters {
                budget.poll()?;
                parameters.push(parameter.clone());
            }
            Some(parameters)
        } else {
            None
        };
        let mut method_type_parameters = Vec::new();
        if let Some(signature) = generic_signature {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(signature.type_parameters.len()).unwrap_or(u64::MAX),
            )?;
            for parameter in signature.type_parameters {
                budget.poll()?;
                method_type_parameters.push(parameter);
            }
        }
        if generic_parameters
            .as_ref()
            .is_some_and(|parameters| parameters.len() != slots.len())
        {
            return Err(Error::unsupported(
                "field_generic_write_parameter_unproved",
                format!("writer method table entry {index} has mismatched Signature parameters"),
            ));
        }
        result.push(SameClassPublishedMethodParameters {
            method: method.item.identity.clone(),
            parameter_slots: slots,
            descriptor_parameters,
            generic_parameters,
            method_type_parameters,
        });
    }
    Ok(result)
}

/// Prove the direct generic superclass parent shape admitted by class-header projection.
pub fn prove_direct_generic_superclass_parent<FResolve>(
    child: &PhysicalDefinitionId,
    parent_name: &[u8],
    argument_count: usize,
    mut resolve_dependency: FResolve,
    budget: &mut Budget,
) -> Result<bool>
where
    FResolve: FnMut(
        &[u8],
        &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Vec<u8>, ClassMemberFacts)>>,
{
    let Some((definition, bytes, facts)) = resolve_dependency(parent_name, budget)? else {
        return Ok(false);
    };
    prove_selected_direct_generic_superclass(
        child,
        &definition,
        parent_name,
        argument_count,
        &facts,
        &bytes,
        budget,
    )
}

/// Borrowed query parameters for proving a class-header interface entry.
pub struct HeaderInterfaceQuery<'a> {
    pub environment: &'a ResolutionEnvironment,
    pub is_single_class_policy: bool,
    pub child: &'a PhysicalDefinitionId,
    pub interface_name: &'a [u8],
    pub argument_count: usize,
}

/// Prove the shape one class-header interface entry claims, falling back to the single Java SE 8
/// `java.lang.Comparable<T>` platform interface fact only after a clean missing resolution.
pub fn prove_header_interface_definition<FResolve, FPlatformResolve>(
    query: HeaderInterfaceQuery<'_>,
    mut resolve_dependency: FResolve,
    mut resolve_platform_class: FPlatformResolve,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<ClassHeaderParentProof>
where
    FResolve: FnMut(
        &[u8],
        &mut ExecutionReport,
        &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Vec<u8>, ClassMemberFacts)>>,
    FPlatformResolve: FnMut(&[u8], &mut Budget) -> Result<ResolutionReport>,
{
    let HeaderInterfaceQuery {
        environment,
        is_single_class_policy,
        child,
        interface_name,
        argument_count,
    } = query;
    if is_single_class_policy {
        return Ok(ClassHeaderParentProof::Unresolved);
    }
    let Some((definition, bytes, facts)) = resolve_dependency(interface_name, execution, budget)?
    else {
        return platform_header_interface_fact(
            environment,
            interface_name,
            argument_count,
            &mut resolve_platform_class,
            execution,
            budget,
        );
    };
    prove_selected_header_interface(
        child,
        &definition,
        interface_name,
        argument_count,
        &facts,
        &bytes,
        budget,
    )
}

fn platform_header_interface_fact<FPlatformResolve>(
    environment: &ResolutionEnvironment,
    interface_name: &[u8],
    argument_count: usize,
    resolve_platform_class: &mut FPlatformResolve,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<ClassHeaderParentProof>
where
    FPlatformResolve: FnMut(&[u8], &mut Budget) -> Result<ResolutionReport>,
{
    if interface_name != b"java/lang/Comparable"
        || argument_count != 1
        || !java8_class_path_runtime(environment)
    {
        return Ok(ClassHeaderParentProof::Unresolved);
    }
    let resolution = resolve_platform_class(interface_name, budget)?;
    merge_execution(execution, resolution.execution.clone());
    if !matches!(&resolution.execution, ExecutionReport::Complete { .. }) {
        return Ok(ClassHeaderParentProof::Unresolved);
    }
    if resolution.state == Some(ResolutionState::Missing)
        && resolution.environment_problems.is_empty()
        && resolution.unresolved_dependencies.is_empty()
        && resolution.candidates.is_empty()
    {
        return Ok(ClassHeaderParentProof::Proved);
    }
    Ok(ClassHeaderParentProof::Unresolved)
}
