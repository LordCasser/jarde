//! Declared source types bound to the definitions selected by this recovery request.
//!
//! Signature syntax alone is not a type identity: substituted arguments retain the loader of
//! their declaration, whereas a parent's own references resolve from that parent's loader.
//! This arena is the source-type domain consumed by variable planning; JVM erasures stay intact.

use crate::report::{
    DeclaredCallArgument, DeclaredCallArgumentSource, DeclaredCallBinding,
    DeclaredGenericMemberTypes, DeclaredGenericType as Ty, DeclaredGenericTypes,
};
use crate::source_proof::{DependencyResult, RecoveryHeaders, ReferenceClassHeader};
use jarde_jvm::resolver::ResolvedMemberRef;
use jarde_reader::{
    budget::{Budget, CountedBudgetDimension as Cost},
    error::Result,
    model::{JvmBytes, PhysicalDefinitionId, SymbolRef},
    signature::{ClassType, SignatureType, TypeArgument, TypeParameter, TypeParameterErasure},
    view::LoaderId,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn intern(types: &mut DeclaredGenericTypes, ty: Ty, budget: &mut Budget) -> Result<usize> {
    for (index, existing) in types.types.iter().enumerate() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if existing == &ty {
            return Ok(index);
        }
    }
    budget.charge(Cost::IrItems, 1)?;
    let index = types.types.len();
    types.types.push(ty);
    Ok(index)
}

fn charge_syntax(ty: &SignatureType, budget: &mut Budget) -> Result<()> {
    budget.poll()?;
    budget.charge(Cost::IrItems, 1)?;
    match ty {
        SignatureType::Array(element) => charge_syntax(element, budget)?,
        SignatureType::Class(class) => {
            for segment in &class.segments {
                budget.charge(Cost::IrItems, 1 + segment.arguments.len() as u64)?;
                for argument in &segment.arguments {
                    match argument {
                        TypeArgument::Exact(ty)
                        | TypeArgument::Extends(ty)
                        | TypeArgument::Super(ty) => charge_syntax(ty, budget)?,
                        TypeArgument::Any => budget.poll()?,
                    }
                }
            }
        }
        SignatureType::Base(_) | SignatureType::TypeVariable(_) => {}
    }
    Ok(())
}

/// Bind one declared type. The environment maps declaration-local variable names to already
/// scoped nodes; substituting an argument copies its node index, never its unbound syntax.
pub fn bind_declared_type<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    syntax: &SignatureType,
    loader: &LoaderId,
    variables: &[(Vec<u8>, usize)],
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<usize>, H::Error> {
    bind_type(types, syntax, loader, variables, headers, budget, 0)
}

fn bind_type<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    syntax: &SignatureType,
    loader: &LoaderId,
    variables: &[(Vec<u8>, usize)],
    headers: &mut H,
    budget: &mut Budget,
    depth: u64,
) -> std::result::Result<DependencyResult<usize>, H::Error> {
    budget.poll()?;
    budget.observe_dependency_depth(depth)?;
    budget.charge(Cost::AnalysisSteps, 1)?;
    let ty = match syntax {
        SignatureType::Base(base) => Ty::Base(*base),
        SignatureType::TypeVariable(name) => {
            for (declared, index) in variables.iter().rev() {
                budget.charge(Cost::AnalysisSteps, 1)?;
                if declared == name {
                    return Ok(DependencyResult::Found(*index));
                }
            }
            return Ok(DependencyResult::Unknown);
        }
        SignatureType::Array(element) => {
            let element = match bind_type(
                types,
                element,
                loader,
                variables,
                headers,
                budget,
                depth + 1,
            )? {
                DependencyResult::Found(element) => element,
                DependencyResult::Missing => return Ok(DependencyResult::Missing),
                DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
            };
            budget.charge(Cost::IrEdges, 1)?;
            Ty::Array(element)
        }
        SignatureType::Class(class) => {
            let Some(segment) = class.segments.last() else {
                return Ok(DependencyResult::Unknown);
            };
            // Parameterized enclosing instances require a separate enclosing receiver. They are
            // preserved by Reader, but this finite source-type domain does not infer that receiver.
            if class.segments[..class.segments.len() - 1]
                .iter()
                .any(|segment| !segment.arguments.is_empty())
            {
                return Ok(DependencyResult::Unknown);
            }
            let header =
                match headers.selected_generic_from(loader, &segment.binary_name, budget)? {
                    DependencyResult::Found(header) => header,
                    DependencyResult::Missing => return Ok(DependencyResult::Missing),
                    DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                    DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
                };
            let Some(signatures) = &header.generic_signatures else {
                return Ok(DependencyResult::Unknown);
            };
            let arity = signatures
                .class
                .as_ref()
                .map_or(0, |(signature, _)| signature.type_parameters.len());
            // Empty arguments represent a physical raw use. It may be retained, but cannot
            // supply bindings when traversing a parameterized parent's declaration below.
            if !segment.arguments.is_empty() && arity != segment.arguments.len() {
                return Ok(DependencyResult::Unknown);
            }
            let mut arguments = Vec::new();
            for argument in &segment.arguments {
                budget.poll()?;
                let TypeArgument::Exact(argument) = argument else {
                    return Ok(DependencyResult::Unknown);
                };
                let argument = match bind_type(
                    types,
                    argument,
                    loader,
                    variables,
                    headers,
                    budget,
                    depth + 1,
                )? {
                    DependencyResult::Found(argument) => argument,
                    DependencyResult::Missing => return Ok(DependencyResult::Missing),
                    DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                    DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
                };
                budget.charge(Cost::IrItems, 1)?;
                budget.charge(Cost::IrEdges, 1)?;
                arguments.push(argument);
            }
            Ty::Reference {
                declaration: ResolvedMemberRef {
                    loader: header.loader,
                    definition: header.definition,
                    member: SymbolRef::Class {
                        owner: JvmBytes(segment.binary_name.clone()),
                    },
                },
                arguments,
            }
        }
    };
    Ok(DependencyResult::Found(intern(types, ty, budget)?))
}

/// Bind an actual class/method's own declared variables before their bounds, which permits
/// recursive bounds. Method variables shadow class names by environment order, not by erasure.
pub type DependencyOutcome<T, E> = std::result::Result<DependencyResult<T>, E>;
pub type BoundTypeVariables = Vec<(Vec<u8>, usize)>;
pub type DeclaredClassTypes = (DeclaredGenericTypes, usize, Vec<usize>);
type ErasedMemberTypes = (Vec<usize>, Option<usize>);

/// Borrowed type-parameter scope inputs for [`bind_declared_parameters`].
#[derive(Clone, Copy)]
pub struct DeclaredParametersInput<'a> {
    pub header: &'a ReferenceClassHeader,
    pub method: Option<(&'a [u8], &'a [u8])>,
    pub parameters: &'a [TypeParameter],
    pub erasures: &'a [TypeParameterErasure],
    pub enclosing: &'a [(Vec<u8>, usize)],
}

pub fn bind_declared_parameters<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    input: DeclaredParametersInput<'_>,
    headers: &mut H,
    budget: &mut Budget,
) -> DependencyOutcome<BoundTypeVariables, H::Error> {
    let DeclaredParametersInput {
        header,
        method,
        parameters,
        erasures,
        enclosing,
    } = input;
    if parameters.len() != erasures.len() {
        return Ok(DependencyResult::Unknown);
    }
    let mut variables = Vec::new();
    budget.charge(Cost::IrItems, enclosing.len() as u64)?;
    variables.extend_from_slice(enclosing);
    for (ordinal, (parameter, erasure)) in parameters.iter().zip(erasures).enumerate() {
        budget.poll()?;
        if parameter.name != erasure.name {
            return Ok(DependencyResult::Unknown);
        }
        let node = intern(
            types,
            Ty::Variable {
                loader: header.loader.clone(),
                owner: header.definition.clone(),
                method: method.map(|(name, descriptor)| {
                    (JvmBytes(name.to_vec()), JvmBytes(descriptor.to_vec()))
                }),
                ordinal,
                name: JvmBytes(parameter.name.clone()),
                erasure: JvmBytes(erasure.descriptor.clone()),
            },
            budget,
        )?;
        budget.charge(Cost::IrItems, 1)?;
        variables.push((parameter.name.clone(), node));
    }
    for (parameter, (_, variable)) in parameters.iter().zip(&variables[enclosing.len()..]) {
        let mut bounds = Vec::new();
        for bound in parameter
            .class_bound
            .iter()
            .chain(&parameter.interface_bounds)
        {
            let bound = match bind_declared_type(
                types,
                bound,
                &header.loader,
                &variables,
                headers,
                budget,
            )? {
                DependencyResult::Found(bound) => bound,
                DependencyResult::Missing => return Ok(DependencyResult::Missing),
                DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
            };
            budget.charge(Cost::IrItems, 1)?;
            budget.charge(Cost::IrEdges, 1)?;
            bounds.push(bound);
        }
        if !types
            .bounds
            .iter()
            .any(|(existing, _)| existing == variable)
        {
            budget.charge(Cost::IrItems, 1)?;
            types.bounds.push((*variable, bounds));
        }
    }
    Ok(DependencyResult::Found(variables))
}

/// Bind a selected class declaration's own Signature without constructing a method IR.
/// This establishes source-type facts only; publishing the declaration still requires the
/// caller's class-level transaction to admit every affected use and write.
pub fn declared_class_types<H: RecoveryHeaders>(
    actual_class: &ResolvedMemberRef,
    header: &ReferenceClassHeader,
    headers: &mut H,
    budget: &mut Budget,
) -> DependencyOutcome<DeclaredClassTypes, H::Error> {
    let SymbolRef::Class { owner } = &actual_class.member else {
        return Ok(DependencyResult::Unknown);
    };
    if actual_class.loader != header.loader || actual_class.definition != header.definition {
        return Ok(DependencyResult::Unknown);
    }
    let selected = match headers.selected_generic_from(&actual_class.loader, &owner.0, budget)? {
        DependencyResult::Found(selected)
            if selected.loader == actual_class.loader
                && selected.definition == actual_class.definition
                && selected.generic_signatures == header.generic_signatures =>
        {
            selected
        }
        DependencyResult::Found(_) | DependencyResult::Unknown => {
            return Ok(DependencyResult::Unknown);
        }
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
    };
    let Some(signatures) = &selected.generic_signatures else {
        return Ok(DependencyResult::Unknown);
    };
    let erased;
    let (signature, erasures) = if let Some((signature, proof)) = &signatures.class {
        (signature, proof.type_parameters.as_slice())
    } else {
        let Some(parent) = &selected.super_name else {
            return Ok(DependencyResult::Unknown);
        };
        let raw = |name: &[u8]| ClassType {
            segments: vec![jarde_reader::signature::ClassTypeSegment {
                binary_name: name.to_vec(),
                arguments: Vec::new(),
            }],
        };
        budget.charge(Cost::IrItems, 2 + selected.interfaces.len() as u64)?;
        erased = jarde_reader::signature::ClassSignature {
            type_parameters: Vec::new(),
            superclass: raw(parent),
            interfaces: selected.interfaces.iter().map(|name| raw(name)).collect(),
        };
        (&erased, &[][..])
    };

    let mut types = DeclaredGenericTypes {
        declaration: Some(actual_class.clone()),
        ..DeclaredGenericTypes::default()
    };
    let variables = match bind_declared_parameters(
        &mut types,
        DeclaredParametersInput {
            header: &selected,
            method: None,
            parameters: &signature.type_parameters,
            erasures,
            enclosing: &[],
        },
        headers,
        budget,
    )? {
        DependencyResult::Found(variables) => variables,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    budget.charge(Cost::IrItems, variables.len() as u64)?;
    types.class_parameters = variables.iter().map(|(_, node)| *node).collect();

    let superclass = match bind_declared_type(
        &mut types,
        &SignatureType::Class(signature.superclass.clone()),
        &selected.loader,
        &variables,
        headers,
        budget,
    )? {
        DependencyResult::Found(node) => node,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    let mut interfaces = Vec::new();
    budget.charge(Cost::IrItems, signature.interfaces.len() as u64)?;
    for interface in &signature.interfaces {
        match bind_declared_type(
            &mut types,
            &SignatureType::Class(interface.clone()),
            &selected.loader,
            &variables,
            headers,
            budget,
        )? {
            DependencyResult::Found(node) => interfaces.push(node),
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        }
    }

    // The same walkers used by method declarations establish bounds, selected parent edges,
    // and which referenced types can be named from this class's actual package/loader.
    prove_declared_relations(&mut types, headers, budget)?;
    for index in 0..types.class_parameters.len() {
        let node = types.class_parameters[index];
        match declared_type_bounds(&mut types, node, headers, budget)? {
            DependencyResult::Found(true) => {}
            DependencyResult::Found(false) | DependencyResult::Unknown => {
                return Ok(DependencyResult::Unknown);
            }
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        }
    }
    for (node, interface) in std::iter::once((superclass, false))
        .chain(interfaces.iter().copied().map(|node| (node, true)))
    {
        let parent = match selected_node(&types, node, headers, budget)? {
            DependencyResult::Found(parent) => parent,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        if (parent.flags & crate::facts::ACC_INTERFACE != 0) != interface {
            return Ok(DependencyResult::Unknown);
        }
        match declared_type_bounds(&mut types, node, headers, budget)? {
            DependencyResult::Found(true) => {}
            DependencyResult::Found(false) | DependencyResult::Unknown => {
                return Ok(DependencyResult::Unknown);
            }
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        }
    }
    Ok(DependencyResult::Found((types, superclass, interfaces)))
}

fn selected_node<H: RecoveryHeaders>(
    types: &DeclaredGenericTypes,
    node: usize,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<ReferenceClassHeader>, H::Error> {
    let Some(Ty::Reference { declaration, .. }) = types.types.get(node) else {
        return Ok(DependencyResult::Unknown);
    };
    let SymbolRef::Class { owner } = &declaration.member else {
        return Ok(DependencyResult::Unknown);
    };
    Ok(
        match headers.selected_generic_from(&declaration.loader, &owner.0, budget)? {
            DependencyResult::Found(header)
                if header.loader == declaration.loader
                    && header.definition == declaration.definition =>
            {
                DependencyResult::Found(header)
            }
            DependencyResult::Found(_) => DependencyResult::Unknown,
            other => other,
        },
    )
}

/// Compose declared parent arguments using bound nodes. A target is the original resolver's
/// physical declaration; a same-named parent in another loader cannot satisfy it. All paths are
/// checked, so a conflicting diamond is Ambiguous and an incomplete branch remains Unknown.
pub fn declared_supertype<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    target: &ResolvedMemberRef,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<usize>, H::Error> {
    Ok(match walk_hierarchy(types, source, Some(target), headers, budget)? {
        DependencyResult::Found(nodes) => nodes.into_iter().find(|node| {
            matches!(&types.types[*node], Ty::Reference { declaration, .. }
                if declaration.loader == target.loader && declaration.definition == target.definition)
        }).map_or(DependencyResult::Missing, DependencyResult::Found),
        DependencyResult::Missing => DependencyResult::Missing,
        DependencyResult::Ambiguous => DependencyResult::Ambiguous,
        DependencyResult::Unknown => DependencyResult::Unknown,
    })
}

fn walk_hierarchy<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    target: Option<&ResolvedMemberRef>,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<Vec<usize>>, H::Error> {
    budget.charge(Cost::IrItems, 1)?;
    // Phase one keeps the original variable loop: every bound branch carries its own variable
    // path, a chain that revisits one of its own variables is a cycle, and only the reference
    // leaves become hierarchy roots. The stack discovers leaves deepest-first, so the reversal
    // restores the walk's original root order.
    let mut pending = Vec::new();
    let mut variables = vec![(source, Vec::new())];
    while let Some((node, mut ancestors)) = variables.pop() {
        budget.poll()?;
        budget.observe_dependency_depth(ancestors.len() as u64)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        match types.types.get(node) {
            Some(Ty::Reference { .. }) => {
                budget.charge(Cost::IrItems, 1)?;
                pending.push((node, 0usize, false));
            }
            Some(Ty::Variable { .. }) => {
                if ancestors.contains(&node) {
                    return Ok(DependencyResult::Unknown);
                }
                let Some((_, bounds)) = types.bounds.iter().find(|(variable, _)| *variable == node)
                else {
                    return Ok(DependencyResult::Unknown);
                };
                if bounds.is_empty() {
                    return Ok(DependencyResult::Unknown);
                }
                budget.charge(Cost::IrItems, 1)?;
                ancestors.push(node);
                for bound in bounds {
                    budget.charge(Cost::IrItems, 1 + ancestors.len() as u64)?;
                    budget.charge(Cost::IrEdges, 1)?;
                    variables.push((*bound, ancestors.clone()));
                }
            }
            _ => return Ok(DependencyResult::Unknown),
        }
    }
    pending.reverse();
    // Phase two walks the applications depth-first over the heap, never the call stack. The
    // active branch's keys sit in one stack indexed by depth, so an edge the walk actually
    // traverses back onto its own branch is a cycle (Unknown), a first repeat on a distinct
    // branch is the diamond's deterministic application, and a diamond of two applications of
    // one physical class is Ambiguous at the moment it surfaces.
    // The erasure mode belongs only to this walk: roots start clear, a node reached erased (or
    // as a raw generic application) hands erasure to its outgoing parent edges, which then use
    // the physical parent names even when the node itself is non-generic. The node's own
    // physical identity, result dedup and member types stay untouched.
    let mut seen: Vec<(usize, Option<bool>)> = Vec::new();
    let mut incomplete = false;
    let mut ancestors: Vec<(LoaderId, PhysicalDefinitionId)> = Vec::new();
    while let Some((node, depth, erased)) = pending.pop() {
        ancestors.truncate(depth);
        budget.poll()?;
        budget.observe_dependency_depth(depth as u64)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        let header = match selected_node(types, node, headers, budget)? {
            DependencyResult::Found(header) => header,
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Missing | DependencyResult::Unknown => {
                incomplete = true;
                continue;
            }
        };
        let key = (header.loader.clone(), header.definition.clone());
        if ancestors.contains(&key) {
            // The walk traversed this edge onto a class already on its own branch: the closure
            // is cyclic, and a proven cycle terminates the walk instead of deferring to whatever
            // verdict a later branch might reach first.
            return Ok(DependencyResult::Unknown);
        }
        let raw_generic = match (&header.generic_signatures, types.types.get(node)) {
            (Some(signatures), Some(Ty::Reference { arguments, .. })) => {
                let formals = signatures.class.as_ref().map_or(&[][..], |(signature, _)| {
                    signature.type_parameters.as_slice()
                });
                !formals.is_empty() && arguments.is_empty()
            }
            _ => false,
        };
        let erased_here = erased || raw_generic;
        // One entry per physical node: `Some(mode)` marks the single expansion mode reached so
        // far, `None` marks both. The same node reached in the other mode still expands once,
        // while a physical conflict between distinct nodes stays Ambiguous.
        let mut slot: Option<usize> = None;
        for (index, (previous, _)) in seen.iter().enumerate() {
            budget.charge(Cost::AnalysisSteps, 1)?;
            let Ty::Reference { declaration, .. } = &types.types[*previous] else {
                unreachable!()
            };
            if declaration.loader == header.loader && declaration.definition == header.definition {
                if *previous != node {
                    return Ok(DependencyResult::Ambiguous);
                }
                slot = Some(index);
                break;
            }
        }
        match slot {
            Some(index) => {
                if seen[index].1 == Some(erased_here) || seen[index].1.is_none() {
                    continue;
                }
                seen[index].1 = None;
            }
            None => {
                budget.charge(Cost::IrItems, 1)?;
                seen.push((node, Some(erased_here)));
            }
        }
        if target.is_some_and(|target| {
            header.loader == target.loader && header.definition == target.definition
        }) {
            continue;
        }
        let Some(signatures) = &header.generic_signatures else {
            incomplete = true;
            continue;
        };
        let Ty::Reference { arguments, .. } = &types.types[node] else {
            unreachable!()
        };
        let parameters = signatures.class.as_ref().map_or(&[][..], |(signature, _)| {
            signature.type_parameters.as_slice()
        });
        if !arguments.is_empty() && parameters.len() != arguments.len() {
            incomplete = true;
            continue;
        }
        budget.charge(Cost::IrItems, parameters.len() as u64)?;
        let variables: Vec<_> = parameters
            .iter()
            .zip(arguments)
            .map(|(parameter, argument)| (parameter.name.clone(), *argument))
            .collect();
        let parents: Vec<_> = if let Some((signature, _)) = &signatures.class
            && !erased_here
            && parameters.len() == arguments.len()
        {
            budget.charge(Cost::IrItems, 1 + signature.interfaces.len() as u64)?;
            for parent in std::iter::once(&signature.superclass).chain(&signature.interfaces) {
                // The temporary syntax is charged before its recursive allocation below.
                for segment in &parent.segments {
                    budget.charge(Cost::IrItems, 1 + segment.arguments.len() as u64)?;
                    for argument in &segment.arguments {
                        if let TypeArgument::Exact(ty)
                        | TypeArgument::Extends(ty)
                        | TypeArgument::Super(ty) = argument
                        {
                            charge_syntax(ty, budget)?;
                        }
                    }
                }
            }
            std::iter::once(&signature.superclass)
                .chain(&signature.interfaces)
                .cloned()
                .collect()
        } else {
            // An erased edge, or a header without a usable class signature, uses the
            // physical parent names with empty bindings.
            budget.charge(
                Cost::IrItems,
                u64::from(header.super_name.is_some()) + header.interfaces.len() as u64,
            )?;
            header
                .super_name
                .iter()
                .chain(&header.interfaces)
                .map(|name| ClassType {
                    segments: vec![jarde_reader::signature::ClassTypeSegment {
                        binary_name: name.clone(),
                        arguments: Vec::new(),
                    }],
                })
                .collect()
        };
        budget.charge(Cost::IrItems, 1)?;
        ancestors.push(key);
        let first = pending.len();
        for parent in parents {
            let parent = match bind_declared_type(
                types,
                &SignatureType::Class(parent),
                &header.loader,
                &variables,
                headers,
                budget,
            )? {
                DependencyResult::Found(parent) => parent,
                DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                DependencyResult::Missing | DependencyResult::Unknown => {
                    incomplete = true;
                    continue;
                }
            };
            budget.charge(Cost::IrItems, 1)?;
            budget.charge(Cost::IrEdges, 1)?;
            pending.push((parent, depth + 1, erased_here));
        }
        // Keep the physical declaration order on top of the heap stack so the next pop is the
        // first-declared parent, while sibling entries reserved by earlier branches stay below.
        pending[first..].reverse();
    }
    Ok(if incomplete {
        DependencyResult::Unknown
    } else {
        budget.charge(Cost::IrItems, seen.len() as u64)?;
        DependencyResult::Found(seen.into_iter().map(|(node, _)| node).collect())
    })
}

/// Assignment in the finite declared-type domain: exact generic arguments, selected ancestor
/// applications, declared variable bounds, and reference-array covariance. It performs neither
/// unchecked conversion nor invocation inference. An incomplete hierarchy is not incompatibility.
pub fn declared_assignable<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    target: usize,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    assignable(types, source, target, headers, budget, &mut Vec::new())
}

/// Check the declaration's actual type-parameter bounds, including substitutions in bounds.
/// Reader's erasure proof deliberately does not establish these source-language constraints.
pub fn declared_type_bounds<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    node: usize,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    let mut pending = vec![node];
    let mut seen = BTreeSet::new();
    budget.charge(Cost::IrItems, 1)?;
    while let Some(node) = pending.pop() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if !seen.insert(node) {
            continue;
        }
        budget.charge(Cost::IrItems, 1)?;
        match types.types.get(node) {
            Some(Ty::Base(_)) => continue,
            Some(Ty::Variable { .. }) => {
                let Some((_, bounds)) = types.bounds.iter().find(|(variable, _)| *variable == node)
                else {
                    return Ok(DependencyResult::Unknown);
                };
                budget.charge(Cost::IrItems, bounds.len() as u64)?;
                pending.extend(bounds.iter().copied());
                continue;
            }
            Some(Ty::Array(component)) => {
                budget.charge(Cost::IrItems, 1)?;
                pending.push(*component);
                continue;
            }
            Some(Ty::Reference { .. }) => {}
            None => return Ok(DependencyResult::Unknown),
        }
        let header = match selected_node(types, node, headers, budget)? {
            DependencyResult::Found(header) => header,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        let Some(signatures) = &header.generic_signatures else {
            return Ok(DependencyResult::Unknown);
        };
        let parameters = signatures.class.as_ref().map_or(&[][..], |(signature, _)| {
            signature.type_parameters.as_slice()
        });
        let Ty::Reference { arguments, .. } = &types.types[node] else {
            unreachable!()
        };
        if arguments.is_empty() {
            continue;
        }
        if arguments.len() != parameters.len() {
            return Ok(DependencyResult::Found(false));
        }
        budget.charge(Cost::IrItems, 2 * arguments.len() as u64)?;
        let variables: Vec<_> = parameters
            .iter()
            .zip(arguments)
            .map(|(parameter, argument)| (parameter.name.clone(), *argument))
            .collect();
        pending.extend(arguments.iter().copied());
        for (parameter, (_, argument)) in parameters.iter().zip(&variables) {
            for bound in parameter
                .class_bound
                .iter()
                .chain(&parameter.interface_bounds)
            {
                let bound = match bind_declared_type(
                    types,
                    bound,
                    &header.loader,
                    &variables,
                    headers,
                    budget,
                )? {
                    DependencyResult::Found(bound) => bound,
                    DependencyResult::Missing => return Ok(DependencyResult::Missing),
                    DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                    DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
                };
                match declared_assignable(types, *argument, bound, headers, budget)? {
                    DependencyResult::Found(true) => {}
                    other => return Ok(other),
                }
            }
        }
    }
    Ok(DependencyResult::Found(true))
}

/// Complete only the type relations and bounds that the bound arena contains. These are
/// request-owned proofs, shared by the final local/call planner; an incomplete source contributes
/// no positive relation and does not erase another independent source's proved relations.
pub fn prove_declared_relations<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<(), H::Error> {
    let mut named = BTreeSet::new();
    let mut index = 0;
    while index < types.types.len() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if matches!(types.types[index], Ty::Reference { .. })
            && let DependencyResult::Found(ancestors) =
                walk_hierarchy(types, index, None, headers, budget)?
        {
            for ancestor in ancestors {
                budget.charge(Cost::IrItems, 1)?;
                budget.charge(Cost::IrEdges, 1)?;
                types.relations.push((index, ancestor));
            }
        }
        if matches!(
            declared_type_bounds(types, index, headers, budget)?,
            DependencyResult::Found(true)
        ) {
            budget.charge(Cost::IrItems, 1)?;
            types.admissible.push(index);
        }
        if let (Some(context), Ty::Reference { declaration, .. }) =
            (&types.declaration, &types.types[index])
            && let SymbolRef::Class { owner } = &declaration.member
            && named.insert(owner.0.clone())
        {
            budget.charge(Cost::IrItems, 1)?;
            if let DependencyResult::Found(header) =
                headers.selected_from(&context.loader, &owner.0, budget)?
            {
                let context_owner = match &context.member {
                    SymbolRef::Method { owner, .. } | SymbolRef::Class { owner } => &owner.0,
                    _ => continue,
                };
                let accessible = header.flags & crate::facts::ACC_PUBLIC != 0
                    || (header.loader == context.loader
                        && crate::source_proof::internal_package(&owner.0)
                            == crate::source_proof::internal_package(context_owner));
                if accessible {
                    budget.charge(Cost::IrItems, 1)?;
                    types.spellings.push((
                        owner.clone(),
                        ResolvedMemberRef {
                            loader: header.loader,
                            definition: header.definition,
                            member: SymbolRef::Class {
                                owner: owner.clone(),
                            },
                        },
                    ));
                }
            }
        }
        index += 1;
    }
    Ok(())
}

/// Consume only completed relations from the same bound graph. `false` means this input did not
/// prove assignment, so the caller must retain its baseline or refuse the affected projection.
pub fn proved_assignment(
    types: &DeclaredGenericTypes,
    source: usize,
    target: usize,
    budget: &mut Budget,
) -> Result<bool> {
    fn visit(
        types: &DeclaredGenericTypes,
        source: usize,
        target: usize,
        seen: &mut Vec<(usize, usize)>,
        budget: &mut Budget,
    ) -> Result<bool> {
        budget.poll()?;
        budget.observe_dependency_depth(seen.len() as u64)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        let (Some(from), Some(to)) = (types.types.get(source), types.types.get(target)) else {
            return Ok(false);
        };
        if source == target {
            return Ok(true);
        }
        if seen.contains(&(source, target)) {
            return Ok(false);
        }
        budget.charge(Cost::IrItems, 1)?;
        seen.push((source, target));
        let result = match (from, to) {
            (Ty::Array(from), Ty::Array(to)) => {
                if matches!(types.types.get(*from), Some(Ty::Base(_)))
                    || matches!(types.types.get(*to), Some(Ty::Base(_)))
                {
                    from == to
                } else {
                    visit(types, *from, *to, seen, budget)?
                }
            }
            (Ty::Variable { .. }, _) => {
                let mut found = false;
                if let Some((_, bounds)) = types
                    .bounds
                    .iter()
                    .find(|(variable, _)| *variable == source)
                {
                    for bound in bounds {
                        if visit(types, *bound, target, seen, budget)? {
                            found = true;
                            break;
                        }
                    }
                }
                found
            }
            (
                Ty::Reference {
                    declaration: source_declaration,
                    arguments: source_arguments,
                },
                Ty::Reference {
                    declaration,
                    arguments,
                },
            ) => {
                if source_declaration == declaration {
                    seen.pop();
                    return Ok(arguments.is_empty() || source_arguments == arguments);
                }
                let mut found = false;
                for (from, ancestor) in &types.relations {
                    budget.charge(Cost::AnalysisSteps, 1)?;
                    if *from != source {
                        continue;
                    }
                    if matches!(types.types.get(*ancestor), Some(Ty::Reference { declaration: actual, arguments: args })
                        if actual == declaration && (arguments.is_empty() || args == arguments))
                    {
                        found = true;
                        break;
                    }
                }
                found
            }
            _ => false,
        };
        seen.pop();
        Ok(result)
    }
    visit(types, source, target, &mut Vec::new(), budget)
}

/// Source spelling uses the same grammar/speller as other Signature consumers, after checking
/// that a variable denotes the visible declaring binder. A shadowed class T cannot be printed
/// as an unrelated method T merely because its raw name is equal.
pub fn spell_declared_type(
    types: &DeclaredGenericTypes,
    node: usize,
    budget: &mut Budget,
) -> Result<Option<String>> {
    fn syntax(
        types: &DeclaredGenericTypes,
        node: usize,
        scope: &[(Vec<u8>, usize)],
        budget: &mut Budget,
        depth: u64,
    ) -> Result<Option<SignatureType>> {
        budget.poll()?;
        budget.observe_dependency_depth(depth)?;
        budget.charge(Cost::IrItems, 1)?;
        Ok(Some(match types.types.get(node) {
            Some(Ty::Base(base)) => SignatureType::Base(*base),
            Some(Ty::Array(element)) => {
                let Some(element) = syntax(types, *element, scope, budget, depth + 1)? else {
                    return Ok(None);
                };
                SignatureType::Array(Box::new(element))
            }
            Some(Ty::Variable { name, .. }) => {
                if scope
                    .iter()
                    .rev()
                    .find(|(visible, _)| visible == &name.0)
                    .map(|(_, variable)| *variable)
                    != Some(node)
                {
                    return Ok(None);
                }
                SignatureType::TypeVariable(name.0.clone())
            }
            Some(Ty::Reference {
                declaration,
                arguments,
            }) => {
                let SymbolRef::Class { owner } = &declaration.member else {
                    return Ok(None);
                };
                let mut bound = false;
                for (name, selected) in &types.spellings {
                    budget.charge(Cost::AnalysisSteps, 1)?;
                    if name == owner {
                        bound = selected == declaration;
                        break;
                    }
                }
                if !bound {
                    return Ok(None);
                }
                // A JVM-selected class is not necessarily nameable by its qualified Java name.
                // Type binders capture the leading identifier, including in static contexts
                // where a class binder itself cannot be used as a source type.
                let Some(qualified) = crate::names::source_class_name(owner) else {
                    return Ok(None);
                };
                let first = qualified
                    .split('.')
                    .next()
                    .expect("a source class name is nonempty");
                for parameter in types
                    .class_parameters
                    .iter()
                    .chain(&types.method_parameters)
                {
                    budget.poll()?;
                    budget.charge(Cost::AnalysisSteps, 1)?;
                    if let Some(Ty::Variable { name, .. }) = types.types.get(*parameter)
                        && crate::names::source_type_parameter_name(&name.0).as_deref()
                            == Some(first)
                    {
                        return Ok(None);
                    }
                }
                let mut args = Vec::new();
                for argument in arguments {
                    let Some(argument) = syntax(types, *argument, scope, budget, depth + 1)? else {
                        return Ok(None);
                    };
                    budget.charge(Cost::IrItems, 1)?;
                    args.push(TypeArgument::Exact(argument));
                }
                SignatureType::Class(ClassType {
                    segments: vec![jarde_reader::signature::ClassTypeSegment {
                        binary_name: owner.0.clone(),
                        arguments: args,
                    }],
                })
            }
            None => return Ok(None),
        }))
    }
    let mut scope = Vec::new();
    let mut erasures = Vec::new();
    // Class binders are visible in a class header and an instance body, not in a static
    // method. A method's own binders remain visible and may shadow a class binder.
    let class_parameters = if types.receiver.is_none()
        && types
            .declaration
            .as_ref()
            .is_some_and(|declaration| matches!(&declaration.member, SymbolRef::Method { .. }))
    {
        &[][..]
    } else {
        types.class_parameters.as_slice()
    };
    for parameter in class_parameters.iter().chain(&types.method_parameters) {
        budget.poll()?;
        let Some(Ty::Variable { name, erasure, .. }) = types.types.get(*parameter) else {
            return Ok(None);
        };
        budget.charge(Cost::IrItems, 2)?;
        scope.push((name.0.clone(), *parameter));
        erasures.push(TypeParameterErasure {
            name: name.0.clone(),
            descriptor: erasure.0.clone(),
        });
    }
    let Some(ty) = syntax(types, node, &scope, budget, 0)? else {
        return Ok(None);
    };
    match crate::generic_source_proof::spell_ordinary_signature_type(&ty, &erasures, budget, 0) {
        Ok(spelling) => Ok(Some(spelling)),
        Err(
            error @ (jarde_reader::error::Error::BudgetExceeded { .. }
            | jarde_reader::error::Error::Cancelled { .. }),
        ) => Err(error),
        Err(_) => Ok(None),
    }
}

/// Spell a method declaration from its already-bound declared type arena.
///
/// This is a header candidate only: it proves no body behavior and publishes nothing. The
/// declaration and method Signature must be the actual selected method retained by the arena;
/// formal names must cover its physical descriptor slots exactly. Unsupported source forms keep
/// the caller's existing descriptor declaration by returning `None`.
pub fn declared_method_declaration(
    types: &DeclaredGenericTypes,
    formal_names: &[(u16, String)],
    raw_name: &[u8],
    access_flags: u16,
    physical_throws: &[String],
    budget: &mut Budget,
) -> Result<Option<String>> {
    use jarde_reader::classfile::{DescriptorKind, descriptor_facts};
    use jarde_reader::signature::TypeParameterErasure;

    const ACC_STATIC: u16 = 0x0008;
    const ACC_VARARGS: u16 = 0x0080;
    const CONSTRUCTOR_FLAGS: u16 = 0x0001 | 0x0002 | 0x0004;
    const SUPPORTED_FLAGS: u16 =
        0x0001 | 0x0002 | 0x0004 | ACC_STATIC | 0x0010 | 0x0020 | 0x0100 | 0x0400 | 0x0800;

    fn admissible_tree(
        types: &DeclaredGenericTypes,
        node: usize,
        budget: &mut Budget,
        depth: u64,
    ) -> Result<bool> {
        budget.poll()?;
        budget.observe_dependency_depth(depth)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if !types.admissible.contains(&node) {
            return Ok(false);
        }
        match types.types.get(node) {
            Some(Ty::Array(component)) => admissible_tree(types, *component, budget, depth + 1),
            Some(Ty::Reference { arguments, .. }) => {
                for argument in arguments {
                    if !admissible_tree(types, *argument, budget, depth + 1)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Some(Ty::Base(_) | Ty::Variable { .. }) => Ok(true),
            None => Ok(false),
        }
    }

    budget.poll()?;
    let is_constructor = raw_name == b"<init>";
    if is_constructor {
        if access_flags & !CONSTRUCTOR_FLAGS != 0
            || (access_flags & CONSTRUCTOR_FLAGS).count_ones() > 1
        {
            return Ok(None);
        }
    } else if access_flags & !SUPPORTED_FLAGS != 0 || access_flags & ACC_VARARGS != 0 {
        return Ok(None);
    }
    let raw_name = JvmBytes(raw_name.to_vec());
    let Some(declaration) = types.declaration.as_ref() else {
        return Ok(None);
    };
    let jarde_reader::model::SymbolRef::Method {
        owner: declared_owner,
        name: declared_name,
        descriptor,
    } = &declaration.member
    else {
        return Ok(None);
    };
    if declared_name != &raw_name {
        return Ok(None);
    }
    let source_name = if is_constructor {
        if declared_owner.0.contains(&b'$') {
            return Ok(None);
        }
        let simple = declared_owner
            .0
            .rsplit(|byte| *byte == b'/')
            .next()
            .unwrap_or(&declared_owner.0);
        let Some(class_name) = crate::names::source_class_name(&JvmBytes(simple.to_vec())) else {
            return Ok(None);
        };
        if !crate::names::is_source_identifier(&class_name) || class_name.contains('$') {
            return Ok(None);
        }
        class_name
    } else {
        let Some(method_name) = crate::names::source_method_name(&raw_name) else {
            return Ok(None);
        };
        method_name
    };
    let Some(signature) = types.method_signature.as_ref() else {
        return Ok(None);
    };
    if is_constructor && (types.result.is_some() || signature.result.is_some()) {
        return Ok(None);
    }
    let descriptor_facts = descriptor_facts(&descriptor.0, DescriptorKind::Method)?;
    let Some(expected_slots) = jarde_jvm::method_ir::parameter_positions(
        &descriptor_facts,
        access_flags & ACC_STATIC != 0,
    ) else {
        return Ok(None);
    };
    if formal_names.len() != expected_slots.len()
        || types.parameters.len() != expected_slots.len()
        || signature.parameters.len() != expected_slots.len()
        || types.result.is_some() != signature.result.is_some()
        || signature.type_parameters.len() != types.method_parameters.len()
    {
        return Ok(None);
    }
    let mut seen_slots = BTreeSet::new();
    let mut seen_names = BTreeSet::new();
    let mut arguments = Vec::with_capacity(formal_names.len());
    let mut erasures =
        Vec::with_capacity(types.class_parameters.len() + types.method_parameters.len());
    for index in 0..types.class_parameters.len() + types.method_parameters.len() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        let node = if index < types.class_parameters.len() {
            types.class_parameters[index]
        } else {
            types.method_parameters[index - types.class_parameters.len()]
        };
        let Some(Ty::Variable {
            loader,
            owner: variable_owner,
            method,
            ordinal,
            name,
            erasure,
        }) = types.types.get(node)
        else {
            return Ok(None);
        };
        let expected_ordinal = if index < types.class_parameters.len() {
            index
        } else {
            index - types.class_parameters.len()
        };
        if loader != &declaration.loader
            || variable_owner != &declaration.definition
            || method
                .as_ref()
                .map(|(method_name, _)| method_name.0.as_slice())
                != if index < types.class_parameters.len() {
                    None
                } else {
                    Some(declared_name.0.as_slice())
                }
            || method
                .as_ref()
                .is_some_and(|(_, method_descriptor)| method_descriptor != descriptor)
            || *ordinal != expected_ordinal
        {
            return Ok(None);
        }
        erasures.push(TypeParameterErasure {
            name: name.0.clone(),
            descriptor: erasure.0.clone(),
        });
    }
    for ((slot, name), (expected_slot, (parameter_slot, node))) in formal_names
        .iter()
        .zip(expected_slots.iter().zip(&types.parameters))
    {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if slot != expected_slot
            || parameter_slot != expected_slot
            || !seen_slots.insert(*slot)
            || !crate::is_java_identifier(name)
            || !seen_names.insert(name.as_str())
            || !admissible_tree(types, *node, budget, 0)?
        {
            return Ok(None);
        }
        let Some(spelling) = spell_declared_type(types, *node, budget)? else {
            return Ok(None);
        };
        let signature_spelling = crate::generic_source_proof::spell_ordinary_signature_type(
            &signature.parameters[arguments.len()],
            &erasures,
            budget,
            0,
        )?;
        if spelling != signature_spelling {
            return Ok(None);
        }
        arguments.push(format!("{spelling} {name}"));
    }
    let result = match (types.result, signature.result.as_ref()) {
        (None, None) => "void".to_owned(),
        (Some(result_node), Some(signature_result)) => {
            if !admissible_tree(types, result_node, budget, 0)? {
                return Ok(None);
            }
            let Some(result) = spell_declared_type(types, result_node, budget)? else {
                return Ok(None);
            };
            if result
                != crate::generic_source_proof::spell_ordinary_signature_type(
                    signature_result,
                    &erasures,
                    budget,
                    0,
                )?
            {
                return Ok(None);
            }
            result
        }
        _ => return Ok(None),
    };

    let mut type_parameters = Vec::with_capacity(signature.type_parameters.len());
    for (index, parameter) in signature.type_parameters.iter().enumerate() {
        budget.poll()?;
        let node = types.method_parameters[index];
        let Some(Ty::Variable {
            name,
            method: Some((method_name, method_descriptor)),
            ordinal,
            ..
        }) = types.types.get(node)
        else {
            return Ok(None);
        };
        let Some(parameter_name) = crate::names::source_type_parameter_name(&parameter.name) else {
            return Ok(None);
        };
        if name.0 != parameter.name
            || method_name != declared_name
            || method_descriptor != descriptor
            || *ordinal != index
        {
            return Ok(None);
        }
        let mut bounds = None;
        for (variable, nodes) in &types.bounds {
            budget.charge(Cost::AnalysisSteps, 1)?;
            if *variable == node {
                bounds = Some(nodes);
                break;
            }
        }
        let Some(bounds) = bounds else {
            return Ok(None);
        };
        if bounds.is_empty() {
            type_parameters.push(parameter_name.to_owned());
            continue;
        }
        let mut spelled_bounds = Vec::with_capacity(bounds.len());
        for bound in bounds {
            if !admissible_tree(types, *bound, budget, 0)? {
                return Ok(None);
            }
            let Some(bound) = spell_declared_type(types, *bound, budget)? else {
                return Ok(None);
            };
            spelled_bounds.push(bound);
        }
        type_parameters.push(format!(
            "{} extends {}",
            parameter_name,
            spelled_bounds.join(" & ")
        ));
    }

    fn is_throwable_node(
        types: &DeclaredGenericTypes,
        node: usize,
        allow_class_vars: bool,
        seen: &mut Vec<usize>,
        budget: &mut Budget,
    ) -> Result<bool> {
        fn is_throwable_reference(ty: &Ty) -> bool {
            matches!(
                ty,
                Ty::Reference {
                    declaration: ResolvedMemberRef {
                        member: SymbolRef::Class { owner },
                        ..
                    },
                    arguments,
                } if owner.0 == b"java/lang/Throwable" && arguments.is_empty()
            )
        }

        budget.poll()?;
        budget.observe_dependency_depth(seen.len() as u64)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if seen.contains(&node) {
            return Ok(false);
        }
        budget.charge(Cost::IrItems, 1)?;
        seen.push(node);
        let proved = match types.types.get(node) {
            Some(ty @ Ty::Reference { .. }) => {
                if is_throwable_reference(ty) {
                    true
                } else {
                    let mut found = false;
                    for &(from, ancestor) in &types.relations {
                        budget.charge(Cost::AnalysisSteps, 1)?;
                        if from == node
                            && types
                                .types
                                .get(ancestor)
                                .is_some_and(is_throwable_reference)
                        {
                            found = true;
                            break;
                        }
                    }
                    found
                }
            }
            Some(Ty::Variable { method, .. }) if allow_class_vars || method.is_some() => {
                // In Java, `java.lang.Throwable` is a class, so no interface bound can
                // extend it; a type variable is assignable to `Throwable` iff its first
                // (class or type-variable) bound is proved assignable to `Throwable`.
                // Static methods cannot reference out-of-scope class type parameters
                // anywhere along the bound chain (`static <X extends E> void bad() throws X`).
                let mut first_bound = None;
                for (variable, bounds) in &types.bounds {
                    budget.charge(Cost::AnalysisSteps, 1)?;
                    if *variable == node {
                        first_bound = bounds.first().copied();
                        break;
                    }
                }
                match first_bound {
                    Some(bound) => is_throwable_node(types, bound, allow_class_vars, seen, budget)?,
                    None => false,
                }
            }
            _ => false,
        };
        seen.pop();
        Ok(proved)
    }

    let throws = if signature.throws.is_empty() {
        // JVMS §4.7.9.1 omits `^` throws entries from `Signature` when all declared
        // exceptions are concrete classes listed in the physical `Exceptions` attribute.
        physical_throws.to_vec()
    } else if signature.throws.len() != physical_throws.len() {
        return Ok(None);
    } else {
        // Lexical scope for throws type variables: method type parameters shadow class type
        // parameters, and static methods exclude class type parameters.
        let allow_class_vars = access_flags & ACC_STATIC == 0;
        let visible_class_parameters = if allow_class_vars {
            types.class_parameters.as_slice()
        } else {
            &[][..]
        };
        let mut spelled = Vec::with_capacity(signature.throws.len());
        for (ty, physical) in signature.throws.iter().zip(physical_throws) {
            budget.poll()?;
            budget.charge(Cost::AnalysisSteps, 1)?;
            match ty {
                SignatureType::Class(class) => {
                    if class.segments.len() != 1 || !class.segments[0].arguments.is_empty() {
                        return Ok(None);
                    }
                    let spelling = crate::generic_source_proof::spell_ordinary_signature_type(
                        ty, &erasures, budget, 0,
                    )?;
                    if &spelling != physical {
                        return Ok(None);
                    }
                    spelled.push(spelling);
                }
                SignatureType::TypeVariable(var_name) => {
                    let mut resolved_node = None;
                    for &node in visible_class_parameters
                        .iter()
                        .chain(&types.method_parameters)
                        .rev()
                    {
                        budget.poll()?;
                        budget.charge(Cost::AnalysisSteps, 1)?;
                        if let Some(Ty::Variable { name, .. }) = types.types.get(node)
                            && name.0 == *var_name
                        {
                            resolved_node = Some(node);
                            break;
                        }
                    }
                    let Some(node) = resolved_node else {
                        return Ok(None);
                    };
                    if !admissible_tree(types, node, budget, 0)? {
                        return Ok(None);
                    }
                    let Some(Ty::Variable { erasure, .. }) = types.types.get(node) else {
                        return Ok(None);
                    };
                    let Some(erased_internal) = erasure
                        .0
                        .strip_prefix(b"L")
                        .and_then(|rest| rest.strip_suffix(b";"))
                    else {
                        return Ok(None);
                    };
                    let Some(erased_spelling) =
                        crate::names::source_class_name(&JvmBytes(erased_internal.to_vec()))
                    else {
                        return Ok(None);
                    };
                    if &erased_spelling != physical {
                        return Ok(None);
                    }
                    if !is_throwable_node(types, node, allow_class_vars, &mut Vec::new(), budget)? {
                        return Ok(None);
                    }
                    let Some(var_spelling) = crate::names::source_type_parameter_name(var_name)
                    else {
                        return Ok(None);
                    };
                    spelled.push(var_spelling.to_owned());
                }
                _ => return Ok(None),
            }
        }
        spelled
    };
    if is_constructor {
        return Ok(Some(
            crate::generic_source_proof::format_generic_constructor_header(
                access_flags,
                &type_parameters,
                &source_name,
                &arguments,
                &throws,
            ),
        ));
    }
    Ok(Some(
        crate::generic_source_proof::format_generic_method_header(
            access_flags,
            &type_parameters,
            &result,
            &source_name,
            &arguments,
            &throws,
        ),
    ))
}

/// Spell a class header from the already-bound class Signature facts. This is only a declaration
/// candidate: the caller still owns nesting, class attributes, and joint publication eligibility.
#[allow(clippy::too_many_arguments)]
pub fn declared_class_declaration(
    types: &DeclaredGenericTypes,
    superclass: usize,
    interfaces: &[usize],
    name: &str,
    this_class: &jarde_reader::model::JvmString,
    flags: u16,
    physical_super: &jarde_reader::model::JvmString,
    physical_interfaces: &[jarde_reader::model::JvmString],
    budget: &mut Budget,
) -> Result<Option<(String, Option<String>)>> {
    budget.poll()?;
    let Some(ResolvedMemberRef {
        loader,
        definition,
        member: SymbolRef::Class { owner },
    }) = types.declaration.as_ref()
    else {
        return Ok(None);
    };
    if owner.0.as_slice() != this_class.raw().0.as_slice()
        || crate::names::class_simple_name(&this_class.raw().0).as_deref() != Some(name)
        || !types.method_parameters.is_empty()
        || interfaces.len() != physical_interfaces.len()
    {
        return Ok(None);
    }

    let variable_identity = |node: usize, ordinal: usize| {
        matches!(types.types.get(node), Some(Ty::Variable {
            loader: variable_loader,
            owner: variable_owner,
            method: None,
            ordinal: variable_ordinal,
            ..
        }) if variable_loader == loader && variable_owner == definition && *variable_ordinal == ordinal)
    };
    let mut type_parameters = Vec::with_capacity(types.class_parameters.len());
    for (ordinal, node) in types.class_parameters.iter().copied().enumerate() {
        budget.poll()?;
        if !variable_identity(node, ordinal) || !types.admissible.contains(&node) {
            return Ok(None);
        }
        let Some(Ty::Variable { name: raw_name, .. }) = types.types.get(node) else {
            return Ok(None);
        };
        let Some(parameter_name) = crate::names::source_type_parameter_name(&raw_name.0) else {
            return Ok(None);
        };
        let Some((_, bounds)) = types.bounds.iter().find(|(variable, _)| *variable == node) else {
            return Ok(None);
        };
        if bounds.is_empty() {
            type_parameters.push(parameter_name.to_owned());
            continue;
        }
        let mut spelled_bounds = Vec::with_capacity(bounds.len());
        for bound in bounds {
            budget.poll()?;
            if !types.admissible.contains(bound) {
                return Ok(None);
            }
            let Some(spelling) = spell_declared_type(types, *bound, budget)? else {
                return Ok(None);
            };
            spelled_bounds.push(spelling);
        }
        type_parameters.push(format!(
            "{} extends {}",
            parameter_name,
            spelled_bounds.join(" & ")
        ));
    }
    let parameters = (!type_parameters.is_empty()).then(|| type_parameters.join(", "));

    let parent_spelling = |node: usize,
                           physical: &jarde_reader::model::JvmString,
                           budget: &mut Budget|
     -> Result<Option<String>> {
        if !types.admissible.contains(&node) {
            return Ok(None);
        }
        let Some(Ty::Reference { declaration, .. }) = types.types.get(node) else {
            return Ok(None);
        };
        let SymbolRef::Class { owner } = &declaration.member else {
            return Ok(None);
        };
        if owner.0.as_slice() != physical.raw().0.as_slice() {
            return Ok(None);
        }
        spell_declared_type(types, node, budget)
    };

    let Some(generic_superclass) = parent_spelling(superclass, physical_super, budget)? else {
        return Ok(None);
    };
    let mut generic_interfaces = Vec::with_capacity(interfaces.len());
    for (node, physical) in interfaces.iter().copied().zip(physical_interfaces) {
        let Some(spelling) = parent_spelling(node, physical, budget)? else {
            return Ok(None);
        };
        generic_interfaces.push(spelling);
    }

    let declaration = crate::declaration::class_declaration_with_types(
        name,
        this_class,
        flags,
        Some(physical_super),
        physical_interfaces,
        parameters.as_deref(),
        Some(&generic_superclass),
        Some(&generic_interfaces),
    );
    Ok(declaration.map(|declaration| (declaration, parameters)))
}

/// The unchanged JVM-level type beside a source declaration. Variables use Reader's checked
/// first-bound erasure; no source name is parsed backwards to recover this fact.
pub fn erased_type(
    types: &DeclaredGenericTypes,
    mut node: usize,
    budget: &mut Budget,
) -> Result<Option<crate::ast::Type>> {
    use crate::ast::Type;
    let mut dimensions = 0;
    while let Some(Ty::Array(component)) = types.types.get(node) {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        dimensions += 1;
        budget.observe_dependency_depth(dimensions)?;
        node = *component;
    }
    budget.poll()?;
    budget.charge(Cost::AnalysisSteps, 1)?;
    let result = match types.types.get(node) {
        Some(Ty::Base(base)) => Some(match base {
            b'Z' => Type::Boolean,
            b'B' => Type::Byte,
            b'C' => Type::Char,
            b'S' => Type::Short,
            b'I' => Type::Int,
            b'J' => Type::Long,
            b'F' => Type::Float,
            b'D' => Type::Double,
            _ => return Ok(None),
        }),
        Some(Ty::Reference { declaration, .. }) => match &declaration.member {
            SymbolRef::Class { owner } => {
                crate::build::spell_class_operand(owner).map(Type::Reference)
            }
            _ => None,
        },
        Some(Ty::Variable { erasure, .. }) => jarde_reader::classfile::descriptor_facts(
            &erasure.0,
            jarde_reader::classfile::DescriptorKind::Field,
        )?
        .single()
        .and_then(crate::lambda::type_of_component),
        Some(Ty::Array(_)) => unreachable!(),
        None => None,
    };
    Ok(result.map(|ty| {
        if dimensions == 0 {
            ty
        } else {
            Type::Reference(format!(
                "{}{}",
                ty.spell(),
                "[]".repeat(dimensions as usize)
            ))
        }
    }))
}

pub(crate) fn has_source_arguments(
    types: &DeclaredGenericTypes,
    mut node: usize,
    budget: &mut Budget,
) -> Result<bool> {
    loop {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        match types.types.get(node) {
            Some(Ty::Variable { .. }) => return Ok(true),
            Some(Ty::Reference { arguments, .. }) => return Ok(!arguments.is_empty()),
            Some(Ty::Array(component)) => node = *component,
            Some(Ty::Base(_)) | None => return Ok(false),
        }
    }
}

/// Whether the same declared Method contract has source arguments in any emitted call position.
/// Every node is examined: each one is polled and charged its own analysis step, so a call whose
/// application already answers yes still pays for its parameters and result and stays stoppable
/// there, as the three separate reads the Builder and the report used to make.
pub(crate) fn method_has_source_arguments(
    types: &DeclaredGenericTypes,
    application: usize,
    parameters: &[usize],
    result: Option<usize>,
    budget: &mut Budget,
) -> Result<bool> {
    let mut typed = false;
    for node in std::iter::once(application)
        .chain(parameters.iter().copied())
        .chain(result)
    {
        typed |= has_source_arguments(types, node, budget)?;
    }
    Ok(typed)
}

/// Whether the Builder writes this bound field through its declaring type application: the
/// application or the field's own source type carries a type argument, or an instance read's
/// actual receiver is typed. Every node is examined, so the step charges and cancellation points
/// stay those of the three separate reads. The report reserves the declaring type's first segment
/// under the same condition for a static field, where no receiver node exists.
pub(crate) fn field_has_source_arguments(
    types: &DeclaredGenericTypes,
    member: &DeclaredGenericMemberTypes,
    receiver_declared_type: Option<usize>,
    budget: &mut Budget,
) -> Result<bool> {
    let DeclaredGenericMemberTypes::Field {
        application, ty, ..
    } = member
    else {
        return Ok(false);
    };
    let mut typed = false;
    for node in [*application, *ty]
        .into_iter()
        .chain(receiver_declared_type)
    {
        typed |= has_source_arguments(types, node, budget)?;
    }
    Ok(typed)
}

/// Qualifying a member by its declaring type must not invalidate protected/private access.
/// The original resolver checked the use; this checks the source qualifier added by recovery.
pub(crate) fn field_qualifier_accessible(
    types: &DeclaredGenericTypes,
    member: &DeclaredGenericMemberTypes,
) -> bool {
    let DeclaredGenericMemberTypes::Field {
        declaration,
        access_flags,
        ..
    } = member
    else {
        return false;
    };
    if access_flags & crate::facts::ACC_PUBLIC != 0 {
        return true;
    }
    let Some(method) = &types.declaration else {
        return false;
    };
    if method.loader == declaration.loader && method.definition == declaration.definition {
        return true;
    }
    match (&method.member, &declaration.member) {
        (SymbolRef::Method { owner: caller, .. }, SymbolRef::Field { owner, .. }) => {
            access_flags & crate::facts::ACC_PRIVATE == 0
                && method.loader == declaration.loader
                && crate::source_proof::internal_package(&caller.0)
                    == crate::source_proof::internal_package(&owner.0)
        }
        _ => false,
    }
}

fn assignable<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    target: usize,
    headers: &mut H,
    budget: &mut Budget,
    ancestors: &mut Vec<(usize, usize)>,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    budget.poll()?;
    budget.observe_dependency_depth(ancestors.len() as u64)?;
    budget.charge(Cost::AnalysisSteps, 1)?;
    let (Some(source_type), Some(target_type)) = (types.types.get(source), types.types.get(target))
    else {
        return Ok(DependencyResult::Unknown);
    };
    if source == target {
        return Ok(DependencyResult::Found(true));
    }
    if ancestors.contains(&(source, target)) {
        return Ok(DependencyResult::Unknown);
    }
    budget.charge(Cost::IrItems, 1)?;
    ancestors.push((source, target));
    let result = match (source_type, target_type) {
        (Ty::Array(source_component), Ty::Array(target_component)) => {
            let (source_component, target_component) = (*source_component, *target_component);
            if matches!(types.types.get(source_component), Some(Ty::Base(_)))
                || matches!(types.types.get(target_component), Some(Ty::Base(_)))
            {
                DependencyResult::Found(source_component == target_component)
            } else {
                assignable(
                    types,
                    source_component,
                    target_component,
                    headers,
                    budget,
                    ancestors,
                )?
            }
        }
        (Ty::Variable { .. }, _) => {
            let Some((_, bounds)) = types
                .bounds
                .iter()
                .find(|(variable, _)| *variable == source)
            else {
                ancestors.pop();
                return Ok(DependencyResult::Unknown);
            };
            budget.charge(Cost::IrItems, bounds.len() as u64)?;
            let bounds = bounds.clone();
            let mut unknown = false;
            let mut matched = false;
            for bound in bounds {
                match assignable(types, bound, target, headers, budget, ancestors)? {
                    DependencyResult::Found(true) => {
                        matched = true;
                        break;
                    }
                    DependencyResult::Found(false) => {}
                    DependencyResult::Missing
                    | DependencyResult::Unknown
                    | DependencyResult::Ambiguous => unknown = true,
                }
            }
            if matched {
                DependencyResult::Found(true)
            } else if unknown {
                DependencyResult::Unknown
            } else {
                DependencyResult::Found(false)
            }
        }
        (
            Ty::Reference { .. },
            Ty::Reference {
                declaration,
                arguments,
            },
        ) => {
            let declaration = declaration.clone();
            budget.charge(Cost::IrItems, arguments.len() as u64)?;
            let arguments = arguments.clone();
            match declared_supertype(types, source, &declaration, headers, budget)? {
                DependencyResult::Found(application) => {
                    let Ty::Reference {
                        arguments: actual, ..
                    } = &types.types[application]
                    else {
                        unreachable!()
                    };
                    DependencyResult::Found(arguments.is_empty() || *actual == arguments)
                }
                DependencyResult::Missing => DependencyResult::Found(false),
                DependencyResult::Ambiguous => DependencyResult::Ambiguous,
                DependencyResult::Unknown => DependencyResult::Unknown,
            }
        }
        // A concrete type cannot be assigned to an unrelated declaration variable. Primitive
        // conversions retain the existing descriptor planner's separate rules.
        _ => DependencyResult::Found(false),
    };
    ancestors.pop();
    Ok(result)
}

/// A type whose source spelling needs the selected class's own variable declarations or arity.
/// The root comes from a declaration or a body use, never from the arena's ambient receiver.
pub(crate) fn declared_type_uses_class_header(
    types: &DeclaredGenericTypes,
    node: usize,
    budget: &mut Budget,
) -> Result<bool> {
    fn visit(
        types: &DeclaredGenericTypes,
        node: usize,
        budget: &mut Budget,
        depth: u64,
    ) -> Result<bool> {
        budget.poll()?;
        budget.observe_dependency_depth(depth)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        let Some(owner) = types.declaration.as_ref() else {
            return Ok(true);
        };
        match types.types.get(node) {
            Some(Ty::Variable {
                loader,
                owner: definition,
                method: None,
                ..
            }) => Ok(*loader == owner.loader && *definition == owner.definition),
            Some(Ty::Reference {
                declaration,
                arguments,
            }) => {
                if declaration.loader == owner.loader
                    && declaration.definition == owner.definition
                    && !arguments.is_empty()
                {
                    return Ok(true);
                }
                for argument in arguments {
                    if visit(types, *argument, budget, depth + 1)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Some(Ty::Array(component)) => visit(types, *component, budget, depth + 1),
            Some(Ty::Base(_) | Ty::Variable { .. }) => Ok(false),
            None => Ok(true),
        }
    }
    visit(types, node, budget, 0)
}

/// Whether a standalone recovery — a method body published with no class transaction and no
/// method declaration beside it — may consume this arena.
///
/// The arena must describe `ir`'s own method. Its facts then close without that declaration's
/// lexical context only when nothing the body would spell needs a header that run cannot publish:
///
/// - no class or method type parameter is bound, and the arena has not asked for a raw class
///   head ([`DeclaredGenericTypes::raw_header_fallback`]);
/// - no bound member is a field, is declared by the current class, or is reached through `this`
///   or one of `this`'s parameterized ancestor applications.
///
/// Everything left — concrete parameters, results, locals and external member types — spells
/// from its own selected definitions. This reads no header and grants no publication decision: a
/// refused arena leaves the caller's erased baseline in place.
pub fn permits_standalone_declared_types(
    ir: &jarde_jvm::method_ir::MethodIr,
    types: &DeclaredGenericTypes,
    budget: &mut Budget,
) -> Result<bool> {
    budget.poll()?;
    let Some(declaration) = ir.declaration() else {
        return Ok(false);
    };
    let Some(current) = types.declaration.as_ref() else {
        return Ok(false);
    };
    let SymbolRef::Method {
        owner,
        name,
        descriptor,
    } = &current.member
    else {
        return Ok(false);
    };
    if current.definition != declaration.identity().owner
        || owner != declaration.class_name()
        || name != declaration.name()
        || descriptor != declaration.descriptor()
    {
        return Ok(false);
    }
    standalone_declared_closure(
        types,
        types.members.iter().map(|(_, member)| member),
        budget,
    )
}

/// The structural half of [`permits_standalone_declared_types`]: the same arena facts decide
/// whichever run presents them, so the verdict is checked without a method IR.
fn standalone_declared_closure<'a>(
    types: &DeclaredGenericTypes,
    members: impl Iterator<Item = &'a DeclaredGenericMemberTypes>,
    budget: &mut Budget,
) -> Result<bool> {
    // A bound type parameter is spelled only by the header that declares it, and a raw head
    // fallback states that the class head this arena needs is already refused.
    if types.raw_header_fallback
        || !types.class_parameters.is_empty()
        || !types.method_parameters.is_empty()
    {
        return Ok(false);
    }
    let Some(current) = types.declaration.as_ref() else {
        return Ok(false);
    };
    for member in members {
        budget.poll()?;
        budget.charge(Cost::IrItems, 1)?;
        // A field's source shape (its qualifier, and the typed write beside a parameterized
        // header) is a class component decision, never a standalone body's.
        let DeclaredGenericMemberTypes::Method {
            declaration,
            application,
            ..
        } = member
        else {
            return Ok(false);
        };
        if declaration.loader == current.loader && declaration.definition == current.definition {
            return Ok(false);
        }
        let Some(receiver) = types.receiver else {
            continue;
        };
        let mut inherited = receiver == *application;
        for (from, ancestor) in &types.relations {
            budget.poll()?;
            budget.charge(Cost::AnalysisSteps, 1)?;
            if *from == receiver && *ancestor == *application {
                inherited = true;
                break;
            }
        }
        // `this.carry(x)` on `Child extends Mid<Foo>` reads its substituted formals from the
        // class head; an unparameterized ancestor such as `Object` depends on no head.
        if inherited && has_source_arguments(types, *application, budget)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Fields that consume their declaring class's variable scope are part of a new class Header
/// transaction even when no Code reads them. Reader has checked these variables against the
/// actual class scope; unavailable Signature metadata is not an empty dependency set.
pub fn class_scope_field_dependencies(
    header: &ReferenceClassHeader,
    budget: &mut Budget,
) -> Result<Option<Vec<usize>>> {
    fn uses_variable(ty: &SignatureType, budget: &mut Budget, depth: u64) -> Result<bool> {
        budget.poll()?;
        budget.observe_dependency_depth(depth)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        match ty {
            SignatureType::TypeVariable(_) => Ok(true),
            SignatureType::Array(component) => uses_variable(component, budget, depth + 1),
            SignatureType::Class(class) => {
                for segment in &class.segments {
                    for argument in &segment.arguments {
                        match argument {
                            TypeArgument::Exact(ty)
                            | TypeArgument::Extends(ty)
                            | TypeArgument::Super(ty)
                                if uses_variable(ty, budget, depth + 1)? =>
                            {
                                return Ok(true);
                            }
                            _ => budget.poll()?,
                        }
                    }
                }
                Ok(false)
            }
            SignatureType::Base(_) => Ok(false),
        }
    }
    budget.poll()?;
    let Some(signatures) = &header.generic_signatures else {
        return Ok(None);
    };
    if signatures
        .class
        .as_ref()
        .is_none_or(|(signature, _)| signature.type_parameters.is_empty())
    {
        return Ok(Some(Vec::new()));
    }
    let mut fields = Vec::new();
    for (index, signature) in signatures.fields.iter().enumerate() {
        budget.charge(Cost::AnalysisSteps, 1)?;
        if let Some(signature) = signature
            && uses_variable(&signature.ty, budget, 0)?
        {
            budget.charge(Cost::IrItems, 1)?;
            fields.push(index);
        }
    }
    Ok(Some(fields))
}

/// Bind one field from the selected class declaration without inventing a method/BCI context.
/// Reader has checked erasure. The caller proves relations/bounds and spelling after binding
/// the entire field cohort, before publishing any declaration.
pub fn bind_declared_field_type<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    header: &ReferenceClassHeader,
    index: usize,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<usize>, H::Error> {
    let Some(actual) = types.declaration.as_ref() else {
        return Ok(DependencyResult::Unknown);
    };
    let SymbolRef::Class { owner } = &actual.member else {
        return Ok(DependencyResult::Unknown);
    };
    if actual.loader != header.loader || actual.definition != header.definition {
        return Ok(DependencyResult::Unknown);
    }
    let selected = match headers.selected_generic_from(&actual.loader, &owner.0, budget)? {
        DependencyResult::Found(selected)
            if selected.loader == header.loader
                && selected.definition == header.definition
                && selected.generic_signatures == header.generic_signatures
                && selected.fields == header.fields =>
        {
            selected
        }
        DependencyResult::Found(_) | DependencyResult::Unknown => {
            return Ok(DependencyResult::Unknown);
        }
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
    };

    let Some(field) = selected.fields.get(index) else {
        return Ok(DependencyResult::Unknown);
    };
    if selected
        .fields
        .iter()
        .enumerate()
        .any(|(other, candidate)| {
            other != index
                && candidate.name.raw() == field.name.raw()
                && candidate.descriptor.raw() == field.descriptor.raw()
        })
    {
        return Ok(DependencyResult::Ambiguous);
    }
    let Some(signatures) = &selected.generic_signatures else {
        return Ok(DependencyResult::Unknown);
    };
    if signatures.fields.len() != selected.fields.len() {
        return Ok(DependencyResult::Unknown);
    }
    let Some(signature) = signatures.fields.get(index).and_then(Option::as_ref) else {
        return Ok(DependencyResult::Unknown);
    };

    let class_formals = signatures.class.as_ref().map_or(&[][..], |(signature, _)| {
        signature.type_parameters.as_slice()
    });
    if class_formals.len() != types.class_parameters.len() {
        return Ok(DependencyResult::Unknown);
    }
    let mut variables = Vec::with_capacity(class_formals.len());
    for (formal, node) in class_formals.iter().zip(&types.class_parameters) {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        let Some(Ty::Variable { name, .. }) = types.types.get(*node) else {
            return Ok(DependencyResult::Unknown);
        };
        if name.0 != formal.name {
            return Ok(DependencyResult::Unknown);
        }
        variables.push((formal.name.clone(), *node));
    }
    if field.access_flags & crate::facts::ACC_STATIC != 0 {
        variables.clear();
    }

    let node = match bind_declared_type(
        types,
        &signature.ty,
        &header.loader,
        &variables,
        headers,
        budget,
    )? {
        DependencyResult::Found(node) => node,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    Ok(DependencyResult::Found(node))
}

/// Instantiate the original resolved member in a proved receiver application. Class variables
/// are substituted by arena index; method inference/capture has no answer in this declared-only
/// domain. The physical descriptor is retained in `declaration` beside the source type.
pub fn declared_member_types<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    declaration: &ResolvedMemberRef,
    bci: u32,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<DeclaredGenericMemberTypes>, H::Error> {
    use jarde_reader::signature::parse_method_signature;
    let application = match declared_supertype(types, source, declaration, headers, budget)? {
        DependencyResult::Found(application) => application,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    let header = match selected_node(types, application, headers, budget)? {
        DependencyResult::Found(header) => header,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    let Some(signatures) = &header.generic_signatures else {
        return Ok(DependencyResult::Unknown);
    };
    let Ty::Reference { arguments, .. } = &types.types[application] else {
        unreachable!()
    };
    let parameters = signatures.class.as_ref().map_or(&[][..], |(signature, _)| {
        signature.type_parameters.as_slice()
    });
    let raw_application = !parameters.is_empty() && arguments.is_empty();
    if !raw_application && arguments.len() != parameters.len() {
        return Ok(DependencyResult::Unknown);
    }
    budget.charge(Cost::IrItems, parameters.len() as u64)?;
    let variables: Vec<_> = parameters
        .iter()
        .zip(arguments)
        .map(|(parameter, argument)| (parameter.name.clone(), *argument))
        .collect();
    let (name, descriptor, fields) = match &declaration.member {
        SymbolRef::Field {
            name, descriptor, ..
        } => (name, descriptor, true),
        SymbolRef::Method {
            name, descriptor, ..
        } => (name, descriptor, false),
        _ => return Ok(DependencyResult::Unknown),
    };
    let table = if fields {
        &header.fields
    } else {
        &header.methods
    };
    let mut selected = None;
    for (index, member) in table.iter().enumerate() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if member.name.raw() == name && member.descriptor.raw() == descriptor {
            if selected.is_some() {
                return Ok(DependencyResult::Ambiguous);
            }
            selected = Some(index);
        }
    }
    let Some(index) = selected else {
        return Ok(DependencyResult::Unknown);
    };
    let is_static = table[index].access_flags & crate::facts::ACC_STATIC != 0;
    // JLS 4.8 erases non-static members declared by the raw class, including a method's
    // own type parameters. Static declarations retain their declaration Signature.
    // The hierarchy walk has already found the actual declaring class application.
    let erased_member = raw_application && !is_static;
    let variables = if is_static || erased_member {
        &[][..]
    } else {
        variables.as_slice()
    };
    let syntax = if erased_member {
        if fields {
            budget.charge(Cost::IrItems, descriptor.0.len() as u64 + 2)?;
            let mut wrapped = b"()".to_vec();
            wrapped.extend_from_slice(&descriptor.0);
            parse_method_signature(&wrapped, budget)?
        } else {
            parse_method_signature(&descriptor.0, budget)?
        }
    } else if fields {
        if let Some(signature) = &signatures.fields[index] {
            charge_syntax(&signature.ty, budget)?;
            jarde_reader::signature::MethodSignature {
                type_parameters: Vec::new(),
                parameters: Vec::new(),
                result: Some(signature.ty.clone()),
                throws: Vec::new(),
            }
        } else {
            budget.charge(Cost::IrItems, descriptor.0.len() as u64 + 2)?;
            let mut wrapped = b"()".to_vec();
            wrapped.extend_from_slice(&descriptor.0);
            parse_method_signature(&wrapped, budget)?
        }
    } else if let Some((signature, _)) = &signatures.methods[index] {
        if !signature.type_parameters.is_empty() {
            return Ok(DependencyResult::Unknown);
        }
        budget.charge(
            Cost::IrItems,
            1 + signature.parameters.len() as u64 + signature.throws.len() as u64,
        )?;
        for ty in signature
            .parameters
            .iter()
            .chain(&signature.result)
            .chain(&signature.throws)
        {
            charge_syntax(ty, budget)?;
        }
        signature.clone()
    } else {
        parse_method_signature(&descriptor.0, budget)?
    };
    let mut parameters = Vec::new();
    let mut result = None;
    let mut throws = Vec::new();
    for (position, ty) in syntax
        .parameters
        .iter()
        .enumerate()
        .chain(syntax.result.iter().map(|ty| (syntax.parameters.len(), ty)))
        .chain(
            syntax
                .throws
                .iter()
                .enumerate()
                .map(|(i, ty)| (syntax.parameters.len() + 1 + i, ty)),
        )
    {
        let ty = match bind_declared_type(types, ty, &header.loader, variables, headers, budget)? {
            DependencyResult::Found(ty) => ty,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        budget.charge(Cost::IrItems, 1)?;
        budget.charge(Cost::IrEdges, 1)?;
        if position < syntax.parameters.len() {
            parameters.push(ty);
        } else if position == syntax.parameters.len() {
            result = Some(ty);
        } else {
            throws.push(ty);
        }
    }
    let (erased_parameters, erased_result) = match bind_erased_member_types(
        types,
        &descriptor.0,
        fields,
        &header.loader,
        headers,
        budget,
    )? {
        DependencyResult::Found(bound) => bound,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    Ok(DependencyResult::Found(if fields {
        let Some(ty) = result else {
            return Ok(DependencyResult::Unknown);
        };
        DeclaredGenericMemberTypes::Field {
            bci,
            declaration: declaration.clone(),
            access_flags: table[index].access_flags,
            application,
            ty,
            erased_ty: erased_result.expect("a parsed field descriptor has its field type"),
        }
    } else {
        DeclaredGenericMemberTypes::Method {
            bci,
            declaration: declaration.clone(),
            application,
            parameters,
            erased_parameters,
            result,
            erased_result,
            throws,
        }
    }))
}

fn bind_erased_member_types<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    descriptor: &[u8],
    field: bool,
    loader: &LoaderId,
    headers: &mut H,
    budget: &mut Budget,
) -> DependencyOutcome<ErasedMemberTypes, H::Error> {
    let wrapped;
    let descriptor = if field {
        budget.charge(Cost::IrItems, descriptor.len() as u64 + 2)?;
        wrapped = [b"()".as_slice(), descriptor].concat();
        wrapped.as_slice()
    } else {
        descriptor
    };
    let syntax = jarde_reader::signature::parse_method_signature(descriptor, budget)?;
    let mut parameters = Vec::new();
    let mut result = None;
    for (position, ty) in syntax
        .parameters
        .iter()
        .enumerate()
        .chain(syntax.result.iter().map(|ty| (syntax.parameters.len(), ty)))
    {
        let node = match bind_declared_type(types, ty, loader, &[], headers, budget)? {
            DependencyResult::Found(node) => node,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        budget.charge(Cost::IrItems, 1)?;
        if position < syntax.parameters.len() {
            parameters.push(node);
        } else {
            result = Some(node);
        }
    }
    Ok(DependencyResult::Found((parameters, result)))
}

/// One position of the strict invocation conversion (JLS 5.3, without boxing): identity,
/// primitive widening, or the widening reference conversion of the bound arena. A raw formal
/// application accepts any parameterization of the same declaration; array conversion peels one
/// dimension at a time, but an immediate primitive component is invariant; a variable source
/// converts through its proved bounds.
/// `Found(true)` proves the conversion, `Found(false)` proves its absence on a complete closure,
/// and any other state leaves it unproved: an incomplete hierarchy is not incompatibility.
///
/// A raw application of a parameterized reference is not a strict widening. Argument
/// applicability leaves it unresolved, because JLS 5.1.9 unchecked conversion can still apply
/// it; specificity and field writes keep the refutation and cannot turn it into a typed cast.
#[derive(Clone, Copy)]
enum RawApplication {
    Strict,
    Argument,
}

/// `mode` belongs to phase-1 argument applicability only when it is [`RawApplication::Argument`].
/// A selected raw application of a parameterized reference formal (the argument itself, or that
/// formal's declaration reached raw along the selected ancestry) is then unresolved. The same
/// mode follows reference-array components of any rank; an immediate primitive component stays
/// invariant. [`RawApplication::Strict`] refutes that mismatch.
fn strict_reference_widening<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    target: usize,
    headers: &mut H,
    budget: &mut Budget,
    depth: u64,
    mode: RawApplication,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    budget.poll()?;
    budget.charge(Cost::AnalysisSteps, 1)?;
    if source == target {
        return Ok(DependencyResult::Found(true));
    }
    if depth > 16 {
        return Ok(DependencyResult::Unknown);
    }
    Ok(match (types.types.get(source), types.types.get(target)) {
        (Some(Ty::Base(from)), Some(Ty::Base(to))) => {
            let (from, to) = (*from, *to);
            // JLS 5.1.2. Identity already returned above. No widening reaches `byte`, `char`,
            // `short`, or `boolean`, and `char` does not widen to `short`.
            DependencyResult::Found(matches!(
                (from, to),
                (b'B', b'S' | b'I' | b'J' | b'F' | b'D')
                    | (b'S' | b'C', b'I' | b'J' | b'F' | b'D')
                    | (b'I', b'J' | b'F' | b'D')
                    | (b'J', b'F' | b'D')
                    | (b'F', b'D')
            ))
        }
        (Some(Ty::Array(from)), Some(Ty::Array(to))) => {
            let (from, to) = (*from, *to);
            if matches!(types.types.get(from), Some(Ty::Base(_)))
                || matches!(types.types.get(to), Some(Ty::Base(_)))
            {
                DependencyResult::Found(from == to)
            } else {
                strict_reference_widening(types, from, to, headers, budget, depth + 1, mode)?
            }
        }
        (
            Some(Ty::Reference { .. }),
            Some(Ty::Reference {
                declaration: target_declaration,
                arguments: target_arguments,
            }),
        ) => {
            let target_declaration = target_declaration.clone();
            let raw_formal = target_arguments.is_empty();
            let target_arguments = target_arguments.clone();
            let application =
                match declared_supertype(types, source, &target_declaration, headers, budget)? {
                    DependencyResult::Found(application) => application,
                    // The complete closure of `source` does not reach the target declaration.
                    DependencyResult::Missing => return Ok(DependencyResult::Found(false)),
                    DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                    DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
                };
            match types.types.get(application) {
                Some(Ty::Reference {
                    arguments: application_arguments,
                    ..
                }) => {
                    if raw_formal || application_arguments == &target_arguments {
                        DependencyResult::Found(true)
                    } else if matches!(mode, RawApplication::Argument)
                        && application_arguments.is_empty()
                    {
                        DependencyResult::Unknown
                    } else {
                        DependencyResult::Found(false)
                    }
                }
                _ => DependencyResult::Unknown,
            }
        }
        (Some(Ty::Array(_)), Some(Ty::Reference { declaration, .. })) => {
            // Every array is an Object, Cloneable and Serializable (JLS 4.10.2), but the array
            // node alone proves no platform header for those classes; the specificity decision
            // stays unproved against them, while an unrelated class is refuted.
            match &declaration.member {
                SymbolRef::Class { owner }
                    if matches!(
                        owner.0.as_slice(),
                        b"java/lang/Object" | b"java/lang/Cloneable" | b"java/io/Serializable"
                    ) =>
                {
                    DependencyResult::Unknown
                }
                _ => DependencyResult::Found(false),
            }
        }
        (Some(Ty::Variable { .. }), _) => {
            variable_widening(types, source, target, headers, budget, depth, mode)?
        }
        _ => DependencyResult::Found(false),
    })
}

/// A variable converts through its declared bounds: one proved bound converts it, only a
/// refutation of every bound is false, and a variable without bounds cannot be decided.
fn variable_widening<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: usize,
    target: usize,
    headers: &mut H,
    budget: &mut Budget,
    depth: u64,
    mode: RawApplication,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    let Some((_, bounds)) = types
        .bounds
        .iter()
        .find(|(variable, _)| *variable == source)
    else {
        return Ok(DependencyResult::Unknown);
    };
    let bounds = bounds.clone();
    if bounds.is_empty() {
        return Ok(DependencyResult::Unknown);
    }
    let mut unproved = Option::<DependencyResult<bool>>::None;
    for bound in bounds {
        match strict_reference_widening(types, bound, target, headers, budget, depth + 1, mode)? {
            DependencyResult::Found(true) => return Ok(DependencyResult::Found(true)),
            DependencyResult::Found(false) => {}
            other => unproved = Some(other),
        }
    }
    Ok(unproved.unwrap_or(DependencyResult::Found(false)))
}

/// Whether every position of `source` widens to the same position of `target`, and the whole
/// reverse conversion does not hold: the strict JLS 15.12.2.5 specificity direction. A refuted
/// forward position decides `Found(false)` whatever else is unproved; with every forward
/// position proved, one refuted reverse position proves strictness and all reverse positions
/// proved refute it; otherwise the undecided state is returned unproved, since an unknown
/// conversion never establishes strictness either way. Two empty formal sets are not strict.
fn formal_set_strictly_more_specific<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    source: &[usize],
    target: &[usize],
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    if source.len() != target.len() || source.is_empty() {
        return Ok(DependencyResult::Found(false));
    }
    let mut unproved = None;
    let mut reverse_refuted = false;
    for (source, target) in source.iter().zip(target) {
        budget.poll()?;
        match strict_reference_widening(
            types,
            *source,
            *target,
            headers,
            budget,
            0,
            RawApplication::Strict,
        )? {
            DependencyResult::Found(true) => {}
            DependencyResult::Found(false) => return Ok(DependencyResult::Found(false)),
            other => unproved = Some(other),
        }
        match strict_reference_widening(
            types,
            *target,
            *source,
            headers,
            budget,
            0,
            RawApplication::Strict,
        )? {
            DependencyResult::Found(true) => {}
            DependencyResult::Found(false) => reverse_refuted = true,
            other => unproved = Some(other),
        }
    }
    Ok(match (unproved, reverse_refuted) {
        (None, true) => DependencyResult::Found(true),
        (None, false) => DependencyResult::Found(false),
        (Some(unproved), _) => unproved,
    })
}

/// One argument's final declared type at an invoke: a proved arena node, or the `null` literal
/// instruction itself, which converts to every reference formal and to no primitive one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CallArgument {
    Null,
    Type(usize),
}

/// Each argument's final declared type at one invoke, in operand order. The receiver sits at the
/// lowest consumed stack depth; the arguments above it keep the descriptor's order. A reference
/// argument needs one proved arena node; a primitive argument carries the exact base type the
/// invoke's own descriptor states (the verifier already attested that conversion). Only the
/// `aconst_null` instruction read directly by the invoke is a bare null source: a null that
/// reached the invoke through a local or a phi is the rendered expression's own type, and the
/// emitter checks the rendered expression for the literal. A missing or ambiguous reference
/// proof returns `None`: the call's declared consumption stays unproved, and no other admission
/// of the same method changes.
#[derive(Clone, Copy)]
struct InvokeTypingContext<'a> {
    ssa: &'a jarde_jvm::method_ir::SsaTable,
    operations: &'a crate::decode::Operations,
    values: &'a BTreeMap<jarde_jvm::method_ir::ValueId, BTreeSet<usize>>,
}

fn invoke_argument_types(
    ctx: InvokeTypingContext<'_>,
    instruction: &jarde_jvm::method_ir::SsaInstruction,
    descriptor: &[u8],
    is_static: bool,
    types: &mut DeclaredGenericTypes,
    budget: &mut Budget,
) -> Result<Option<Vec<CallArgument>>> {
    let InvokeTypingContext {
        ssa,
        operations,
        values,
    } = ctx;
    use jarde_jvm::method_ir::{Definition, Slot, Value};
    let Ok(facts) = jarde_reader::classfile::descriptor_facts(
        descriptor,
        jarde_reader::classfile::DescriptorKind::Method,
    ) else {
        return Ok(None);
    };
    let parameters: Vec<&[u8]> = facts
        .parameters()
        .iter()
        .filter_map(|parameter| parameter.bytes(descriptor))
        .collect();
    let mut operands: Vec<(u32, jarde_jvm::method_ir::ValueId)> = instruction
        .reads()
        .iter()
        .filter_map(|(slot, value)| match slot {
            Slot::Stack(depth) => Some((*depth, *value)),
            _ => None,
        })
        .collect();
    if !is_static {
        let Some(receiver) = operands.iter().map(|(depth, _)| *depth).min() else {
            return Ok(None);
        };
        operands.retain(|(depth, _)| *depth != receiver);
    }
    operands.sort_by_key(|(depth, _)| *depth);
    budget.charge(Cost::IrItems, operands.len() as u64)?;
    if operands.len() != parameters.len() {
        return Ok(None);
    }
    budget.charge(Cost::IrItems, operands.len() as u64)?;
    let mut arguments = Vec::with_capacity(operands.len());
    for (position, (_, value)) in operands.iter().enumerate() {
        let parameter = parameters[position];
        let base = match ssa.value(*value).ty() {
            Value::Int if matches!(parameter, [b'Z' | b'B' | b'C' | b'S' | b'I']) => parameter[0],
            Value::Long if parameter == *b"J" => b'J',
            Value::Float if parameter == *b"F" => b'F',
            Value::Double if parameter == *b"D" => b'D',
            Value::Ref(_) => {
                let Some(nodes) = values.get(value) else {
                    return Ok(None);
                };
                if nodes.len() != 1 {
                    return Ok(None);
                }
                arguments.push(CallArgument::Type(
                    *nodes.iter().next().expect("the single proved node"),
                ));
                continue;
            }
            Value::Null => {
                let literal = matches!(
                    ssa.value(*value).def(),
                    Definition::Instruction { bci, .. }
                        if matches!(
                            operations.get(*bci),
                            Some(crate::facts::Operation::Push(
                                crate::facts::ConstantValue::Null
                            ))
                        )
                );
                if !literal || !values.get(value).is_some_and(BTreeSet::is_empty) {
                    return Ok(None);
                }
                arguments.push(CallArgument::Null);
                continue;
            }
            _ => return Ok(None),
        };
        arguments.push(CallArgument::Type(intern(types, Ty::Base(base), budget)?));
    }
    Ok(Some(arguments))
}

/// Bind the constant-pool owner in the caller's domain and find its application in every
/// possible receiver. The resolver's declaring application still owns member substitution.
fn call_lookup_application<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    target: &crate::facts::CallTarget,
    declaring_application: usize,
    receivers: &BTreeSet<usize>,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<Option<usize>, H::Error> {
    use crate::facts::{ACC_INTERFACE, InvokeKind};
    let interface = match target.kind() {
        InvokeKind::Virtual => false,
        InvokeKind::Interface => true,
        InvokeKind::Static | InvokeKind::Special => return Ok(Some(declaring_application)),
    };
    let owner = target.raw_owner();
    let caller_loader = headers.caller_loader().clone();
    let DependencyResult::Found(header) =
        headers.selected_generic_from(&caller_loader, &owner.0, budget)?
    else {
        return Ok(None);
    };
    if (header.flags & ACC_INTERFACE != 0) != interface {
        return Ok(None);
    }
    let lookup = ResolvedMemberRef {
        loader: header.loader,
        definition: header.definition,
        member: SymbolRef::Class {
            owner: owner.clone(),
        },
    };
    if matches!(&types.types[declaring_application], Ty::Reference { declaration, .. }
        if declaration == &lookup)
    {
        // Every receiver has already proved this exact declaring application.
        return Ok(Some(declaring_application));
    }
    let mut application = None;
    for &receiver in receivers {
        let DependencyResult::Found(next) =
            declared_supertype(types, receiver, &lookup, headers, budget)?
        else {
            return Ok(None);
        };
        if !matches!(&types.types[next], Ty::Reference { declaration, .. } if declaration == &lookup)
            || application.is_some_and(|previous| previous != next)
        {
            return Ok(None);
        }
        application = Some(next);
    }
    Ok(application)
}

struct OverloadCandidate {
    descriptor: JvmBytes,
    formals: Vec<usize>,
    actual: bool,
    cast_adaptable: bool,
}

/// Collect the substituted overload inventory once before trying any argument vector.
/// `Found(None)` is a known census refusal, such as a bridge or varargs member.
fn overload_inventory<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    member: &DeclaredGenericMemberTypes,
    lookup_application: usize,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<Option<Vec<OverloadCandidate>>>, H::Error> {
    const ACC_PROTECTED: u16 = 0x0004;
    const ACC_VARARGS: u16 = 0x0080;
    let DeclaredGenericMemberTypes::Method {
        declaration,
        parameters,
        bci,
        ..
    } = member
    else {
        return Ok(DependencyResult::Unknown);
    };
    let SymbolRef::Method {
        name, descriptor, ..
    } = &declaration.member
    else {
        return Ok(DependencyResult::Unknown);
    };
    let is_constructor = name.0 == b"<init>";
    budget.charge(Cost::IrItems, descriptor.0.len() as u64)?;
    let applications = if is_constructor {
        // JLS §8.8: constructors are not inherited; only constructors declared directly by
        // the target application participate in overload resolution.
        if !matches!(
            types.types.get(lookup_application),
            Some(Ty::Reference { .. })
        ) {
            return Ok(DependencyResult::Unknown);
        }
        vec![lookup_application]
    } else {
        match walk_hierarchy(types, lookup_application, None, headers, budget)? {
            DependencyResult::Found(applications) => applications,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        }
    };
    let mut original_found = false;
    let mut inventory = Vec::new();
    for application in applications {
        let Ty::Reference {
            declaration: class, ..
        } = &types.types[application]
        else {
            unreachable!()
        };
        let SymbolRef::Class { owner } = &class.member else {
            return Ok(DependencyResult::Unknown);
        };
        let owner = owner.clone();
        let header = match selected_node(types, application, headers, budget)? {
            DependencyResult::Found(header) => header,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        for candidate in &header.methods {
            budget.poll()?;
            budget.charge(Cost::AnalysisSteps, 1)?;
            if candidate.name.raw() != name {
                continue;
            }
            let actual = header.loader == declaration.loader
                && header.definition == declaration.definition
                && candidate.descriptor.raw() == descriptor;
            let public = candidate.access_flags & crate::facts::ACC_PUBLIC != 0;
            if candidate.access_flags & (crate::facts::ACC_BRIDGE | crate::facts::ACC_SYNTHETIC)
                != 0
            {
                return Ok(DependencyResult::Found(None));
            }
            let cast_adaptable = if is_constructor {
                let protected = candidate.access_flags & ACC_PROTECTED != 0;
                let private = candidate.access_flags & crate::facts::ACC_PRIVATE != 0;
                if u8::from(public) + u8::from(protected) + u8::from(private) > 1 {
                    return Ok(DependencyResult::Found(None));
                }
                let caller = types
                    .declaration
                    .as_ref()
                    .and_then(|current| match &current.member {
                        SymbolRef::Method { owner, .. } | SymbolRef::Class { owner } => {
                            Some((&current.loader, &current.definition, owner.0.as_slice()))
                        }
                        _ => None,
                    });
                let same_class = caller.is_some_and(|(caller_loader, caller_def, _)| {
                    *caller_loader == header.loader && *caller_def == header.definition
                });
                let same_package = caller.is_some_and(|(caller_loader, _, caller_owner)| {
                    *caller_loader == header.loader
                        && crate::source_proof::internal_package(caller_owner)
                            == crate::source_proof::internal_package(&owner.0)
                });
                // JLS §6.6 constructor accessibility:
                // - same class (`this(...)`): all non-bridge, non-synthetic constructors;
                // - direct superclass (`super(...)`): `public`, `protected`, or same-loader
                //   same-package package-private; `private` and cross-package package-private
                //   are inaccessible (skip from competitors; refuse if `actual`).
                let accessible = same_class || public || protected || (!private && same_package);
                if !accessible {
                    if actual {
                        return Ok(DependencyResult::Found(None));
                    }
                    continue;
                }
                true
            } else {
                // A private method declared by the class whose body we are typing is a real
                // candidate: `invokespecial` of that method is not `super`, and its same-class
                // siblings stay in the specificity check. A private method of any other class in
                // the hierarchy is neither inherited nor accessible, so it is skipped instead of
                // competing. Every other non-public target, and every bridge, still refuses the
                // binding rather than being dropped as if it were absent.
                let current_class_private = candidate.access_flags & crate::facts::ACC_PRIVATE != 0
                    && types.declaration.as_ref().is_some_and(|current| {
                        current.loader == header.loader && current.definition == header.definition
                    });
                if actual && !(public || current_class_private) {
                    return Ok(DependencyResult::Found(None));
                }
                if candidate.access_flags & crate::facts::ACC_PRIVATE != 0 && !current_class_private
                {
                    continue;
                }
                public
            };
            // The inventory only models fixed-arity members.
            if candidate.access_flags & ACC_VARARGS != 0 {
                return Ok(DependencyResult::Found(None));
            }
            budget.charge(Cost::IrItems, candidate.descriptor.raw().0.len() as u64)?;
            let facts = jarde_reader::classfile::descriptor_facts(
                &candidate.descriptor.raw().0,
                jarde_reader::classfile::DescriptorKind::Method,
            )?;
            if facts.parameters().len() != parameters.len() {
                continue;
            }
            let candidate_ref = ResolvedMemberRef {
                loader: header.loader.clone(),
                definition: header.definition.clone(),
                member: SymbolRef::Method {
                    owner: owner.clone(),
                    name: name.clone(),
                    descriptor: candidate.descriptor.raw().clone(),
                },
            };
            let candidate_parameters = match declared_member_types(
                types,
                application,
                &candidate_ref,
                *bci,
                headers,
                budget,
            )? {
                DependencyResult::Found(DeclaredGenericMemberTypes::Method {
                    parameters: candidate_parameters,
                    ..
                }) => candidate_parameters,
                DependencyResult::Missing => return Ok(DependencyResult::Missing),
                DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                DependencyResult::Found(_) | DependencyResult::Unknown => {
                    return Ok(DependencyResult::Unknown);
                }
            };
            original_found |= actual;
            budget.charge(Cost::IrItems, 1)?;
            inventory.push(OverloadCandidate {
                descriptor: candidate.descriptor.raw().clone(),
                formals: candidate_parameters,
                actual,
                cast_adaptable,
            });
        }
    }
    Ok(if original_found {
        DependencyResult::Found(Some(inventory))
    } else {
        DependencyResult::Missing
    })
}

/// JLS phase 1 applicability. One refuted position excludes the candidate even if other
/// positions could not be decided.
fn call_applicability<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    arguments: &[CallArgument],
    formals: &[usize],
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    if arguments.len() != formals.len() {
        return Ok(DependencyResult::Found(false));
    }
    let mut applicability = DependencyResult::Found(true);
    for (argument, formal) in arguments.iter().zip(formals) {
        budget.charge(Cost::AnalysisSteps, 1)?;
        let conversion = match *argument {
            CallArgument::Null => match types.types.get(*formal) {
                Some(Ty::Base(_)) => DependencyResult::Found(false),
                Some(_) => DependencyResult::Found(true),
                None => DependencyResult::Unknown,
            },
            CallArgument::Type(source) => strict_reference_widening(
                types,
                source,
                *formal,
                headers,
                budget,
                0,
                RawApplication::Argument,
            )?,
        };
        match conversion {
            DependencyResult::Found(true) => {}
            DependencyResult::Found(false) => return Ok(DependencyResult::Found(false)),
            other => applicability = other,
        }
    }
    Ok(applicability)
}

fn select_overload<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    inventory: &[OverloadCandidate],
    original: &OverloadCandidate,
    arguments: &[CallArgument],
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    let mut unproved_applicability = None;
    let mut blocked = false;
    for candidate in inventory {
        budget.charge(Cost::AnalysisSteps, 1)?;
        // Same erasure and substituted formals are an override view. Equal formals with a
        // different descriptor still compete.
        if candidate.actual
            || (candidate.descriptor == original.descriptor
                && candidate.formals == original.formals)
        {
            continue;
        }
        let applicability =
            call_applicability(types, arguments, &candidate.formals, headers, budget)?;
        if matches!(applicability, DependencyResult::Found(false)) {
            continue;
        }
        let specificity = formal_set_strictly_more_specific(
            types,
            &original.formals,
            &candidate.formals,
            headers,
            budget,
        )?;
        if !matches!(applicability, DependencyResult::Found(_)) {
            // Strict dominance suffices for an uncast winner even if the competitor might
            // apply. An unrelated blocker cannot turn that uncertainty into cast authority.
            if !matches!(specificity, DependencyResult::Found(true)) {
                return Ok(applicability);
            }
            unproved_applicability = Some(applicability);
            continue;
        }
        match specificity {
            DependencyResult::Found(true) => {}
            DependencyResult::Found(false) => blocked = true,
            other => return Ok(other),
        }
    }
    Ok(if blocked {
        unproved_applicability.unwrap_or(DependencyResult::Found(false))
    } else {
        DependencyResult::Found(true)
    })
}

/// Plan one invoke's declared consumption from the overloads of its symbolic lookup
/// application, with the minimal reference argument adaptations that select the bound original
/// physical overload. `Found(Some(plan))` publishes the plan; `Found(None)` is a proved refusal
/// that leaves the call unproved without touching any other admission of the same method; every
/// other state is returned as it is.
///
/// The inventory and phase-1 selection are the ones `declared_call_binding` documents. The
/// original no-cast winner is kept whenever it is proved. Only a fully known refusal is adapted:
/// the resolved member must be applicable on its own, no competitor's applicability may be
/// unproved (an unknown never authorizes a cast), and every competitor must be public (a member
/// hidden from the caller's package keeps the conservative refusal). A cast goes only to a
/// position whose argument is the null literal or strictly widens to the resolved formal (an
/// upcast, never a narrowing cast or a runtime check) and whose source differs from that formal;
/// casting exactly the resolved formal makes every competitor needing a strictly smaller type
/// there inapplicable, as javac then no longer sees it. Subsets are tried by number of changed
/// operands, so a one-position fix never gains extra casts, and the adapted vector must itself
/// prove the original the unique winner. The receipt keeps each argument's own original source;
/// the emitter proves the cast against the physical formal.
fn plan_declared_call_binding<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    member: &DeclaredGenericMemberTypes,
    lookup_application: usize,
    arguments: &[CallArgument],
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<Option<Vec<DeclaredCallArgument>>>, H::Error> {
    let DeclaredGenericMemberTypes::Method { parameters, .. } = member else {
        return Ok(DependencyResult::Unknown);
    };
    let inventory = match overload_inventory(types, member, lookup_application, headers, budget)? {
        DependencyResult::Found(Some(inventory)) => inventory,
        DependencyResult::Found(None) => return Ok(DependencyResult::Found(None)),
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    let Some(original) = inventory.iter().find(|candidate| candidate.actual) else {
        return Ok(DependencyResult::Missing);
    };
    if original.formals != *parameters {
        return Ok(DependencyResult::Unknown);
    }
    match call_applicability(types, arguments, parameters, headers, budget)? {
        DependencyResult::Found(true) => {}
        DependencyResult::Found(false) => return Ok(DependencyResult::Found(None)),
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    }
    let receipt = |adapted: &[CallArgument], budget: &mut Budget| -> Result<_> {
        budget.charge(Cost::IrItems, arguments.len() as u64)?;
        Ok(DependencyResult::Found(Some(
            arguments
                .iter()
                .zip(adapted)
                .map(|(source, target)| DeclaredCallArgument {
                    source: match source {
                        CallArgument::Null => DeclaredCallArgumentSource::NullLiteral,
                        CallArgument::Type(node) => DeclaredCallArgumentSource::Type(*node),
                    },
                    cast_to_formal: source != target,
                })
                .collect(),
        )))
    };
    match select_overload(types, &inventory, original, arguments, headers, budget)? {
        DependencyResult::Found(true) => return Ok(receipt(arguments, budget)?),
        DependencyResult::Found(false) => {}
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    }
    if !inventory.iter().all(|candidate| candidate.cast_adaptable) {
        return Ok(DependencyResult::Found(None));
    }
    // Applicability already proved that the original arguments widen to these formals.
    let mut positions = Vec::new();
    for (position, (&argument, &formal)) in arguments.iter().zip(parameters).enumerate() {
        budget.charge(Cost::AnalysisSteps, 1)?;
        if argument != CallArgument::Type(formal)
            && matches!(
                types.types.get(formal),
                Some(Ty::Reference { .. } | Ty::Array(_) | Ty::Variable { .. })
            )
        {
            budget.charge(Cost::IrItems, 1)?;
            positions.push(position);
        }
    }
    if positions.is_empty() {
        return Ok(DependencyResult::Found(None));
    }
    budget.charge(Cost::IrItems, arguments.len() as u64)?;
    let mut adapted = arguments.to_vec();
    for count in 1..=positions.len() {
        budget.charge(Cost::IrItems, count as u64)?;
        let mut chosen = (0..count).collect::<Vec<_>>();
        let mut unproved = None;
        loop {
            budget.charge(Cost::AnalysisSteps, 1 + arguments.len() as u64)?;
            adapted.copy_from_slice(arguments);
            for &index in &chosen {
                let position = positions[index];
                adapted[position] = CallArgument::Type(parameters[position]);
            }
            match select_overload(types, &inventory, original, &adapted, headers, budget)? {
                DependencyResult::Found(true) => return Ok(receipt(&adapted, budget)?),
                DependencyResult::Found(false) => {}
                DependencyResult::Missing => unproved = Some(DependencyResult::Missing),
                DependencyResult::Ambiguous => unproved = Some(DependencyResult::Ambiguous),
                DependencyResult::Unknown => unproved = Some(DependencyResult::Unknown),
            }
            let Some(last) = chosen
                .iter()
                .enumerate()
                .rposition(|(offset, index)| *index < positions.len() - count + offset)
            else {
                break;
            };
            chosen[last] += 1;
            for offset in last + 1..count {
                chosen[offset] = chosen[offset - 1] + 1;
            }
        }
        if let Some(unproved) = unproved {
            return Ok(unproved);
        }
    }
    Ok(DependencyResult::Found(None))
}

/// Admit one invoke's declared consumption from the published declarations of its receiver
/// application, without any argument adaptation: `argument_types` carries each argument's
/// proved source node from the current value state; an absent, non-single or non-convertible
/// argument set leaves the call unproved (`Found(false)`) without touching any other admission
/// of the same method. The erased consistency check and the no-adaptation callers use this
/// entry; the invoke sites plan through `plan_declared_call_binding`, the same reasoning.
///
/// The set of candidates is the same-name, non-bridge, non-synthetic members of the application's
/// hierarchy closure. Phase 1 (JLS 15.12.2.2) keeps the fixed-arity non-varargs members every
/// proved argument strictly converts to; the resolved physical member must then be the unique
/// strictly more specific winner (JLS 15.12.2.5) whose erasure descriptor is the invoke's own
/// descriptor and whose defining class is the resolver's physical member. Same-erasure candidates
/// with equal substituted formals are override views of that one member, not competing overloads;
/// equal substituted formals with a different erasure stay a collision (both maximally specific)
/// and refuse, exactly as javac reports the ambiguity. Phase 2/3 (boxing, varargs) and unprovable
/// sibling formals still refuse: only a phase-1 selection is modeled.
pub fn declared_call_binding<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    member: &DeclaredGenericMemberTypes,
    argument_types: Option<&[usize]>,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<bool>, H::Error> {
    let DeclaredGenericMemberTypes::Method { application, .. } = member else {
        return Ok(DependencyResult::Unknown);
    };
    let inventory = match overload_inventory(types, member, *application, headers, budget)? {
        DependencyResult::Found(Some(inventory)) => inventory,
        DependencyResult::Found(None) => return Ok(DependencyResult::Found(false)),
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    let Some(original) = inventory.iter().find(|candidate| candidate.actual) else {
        return Ok(DependencyResult::Missing);
    };
    let Some(argument_types) = argument_types else {
        return Ok(DependencyResult::Found(false));
    };
    budget.charge(Cost::IrItems, argument_types.len() as u64)?;
    let arguments = argument_types
        .iter()
        .copied()
        .map(CallArgument::Type)
        .collect::<Vec<_>>();
    match call_applicability(types, &arguments, &original.formals, headers, budget)? {
        DependencyResult::Found(true) => {
            select_overload(types, &inventory, original, &arguments, headers, budget)
        }
        other => Ok(other),
    }
}

/// Establish this method's own declaration in the bound domain. This does not publish its
/// Signature: the class transaction still has to admit every affected write and use.
pub fn declared_method_types<H: RecoveryHeaders>(
    ir: &jarde_jvm::method_ir::MethodIr,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<DeclaredGenericTypes>, H::Error> {
    use jarde_reader::{
        classfile::{DescriptorKind, descriptor_facts},
        signature::parse_method_signature,
    };
    let Some(declaration) = ir.declaration() else {
        return Ok(DependencyResult::Unknown);
    };
    let loader = headers.caller_loader().clone();
    let header =
        match headers.selected_generic_from(&loader, &declaration.class_name().0, budget)? {
            DependencyResult::Found(header)
                if header.definition == declaration.identity().owner =>
            {
                header
            }
            DependencyResult::Found(_) | DependencyResult::Unknown => {
                return Ok(DependencyResult::Unknown);
            }
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        };
    let Some(signatures) = &header.generic_signatures else {
        return Ok(DependencyResult::Unknown);
    };
    let mut types = DeclaredGenericTypes::default();
    let class_variables = if let Some((signature, proof)) = &signatures.class {
        match bind_declared_parameters(
            &mut types,
            DeclaredParametersInput {
                header: &header,
                method: None,
                parameters: &signature.type_parameters,
                erasures: &proof.type_parameters,
                enclosing: &[],
            },
            headers,
            budget,
        )? {
            DependencyResult::Found(variables) => variables,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        }
    } else {
        Vec::new()
    };
    budget.charge(Cost::IrItems, class_variables.len() as u64)?;
    types.class_parameters = class_variables.iter().map(|(_, node)| *node).collect();
    let identity = declaration.identity();
    let mut selected = None;
    for (index, member) in header.methods.iter().enumerate() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if member.name.raw() == &identity.name && member.descriptor.raw() == &identity.descriptor {
            if selected.is_some() {
                return Ok(DependencyResult::Ambiguous);
            }
            selected = Some(index);
        }
    }
    let Some(index) = selected else {
        return Ok(DependencyResult::Unknown);
    };
    let erased;
    types.declaration = Some(ResolvedMemberRef {
        loader: header.loader.clone(),
        definition: header.definition.clone(),
        member: SymbolRef::Method {
            owner: declaration.class_name().clone(),
            name: identity.name.clone(),
            descriptor: identity.descriptor.clone(),
        },
    });
    let (syntax, variables) = if let Some((signature, proof)) = &signatures.methods[index] {
        let variables = match bind_declared_parameters(
            &mut types,
            DeclaredParametersInput {
                header: &header,
                method: Some((&identity.name.0, &identity.descriptor.0)),
                parameters: &signature.type_parameters,
                erasures: &proof.type_parameters,
                enclosing: &class_variables,
            },
            headers,
            budget,
        )? {
            DependencyResult::Found(variables) => variables,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        budget.charge(Cost::IrItems, signature.type_parameters.len() as u64)?;
        types.method_parameters = variables[class_variables.len()..]
            .iter()
            .map(|(_, node)| *node)
            .collect();
        for ty in signature
            .parameters
            .iter()
            .chain(&signature.result)
            .chain(&signature.throws)
        {
            charge_syntax(ty, budget)?;
        }
        for parameter in &signature.type_parameters {
            for bound in parameter
                .class_bound
                .iter()
                .chain(&parameter.interface_bounds)
            {
                charge_syntax(bound, budget)?;
            }
        }
        types.method_signature = Some(signature.clone());
        (signature, variables)
    } else {
        erased = parse_method_signature(&identity.descriptor.0, budget)?;
        (&erased, class_variables)
    };
    let is_static = header.methods[index].access_flags & crate::facts::ACC_STATIC != 0;
    if !is_static {
        let owner = Ty::Reference {
            declaration: ResolvedMemberRef {
                loader: header.loader.clone(),
                definition: header.definition.clone(),
                member: SymbolRef::Class {
                    owner: declaration.class_name().clone(),
                },
            },
            arguments: types.class_parameters.clone(),
        };
        budget.charge(Cost::IrItems, types.class_parameters.len() as u64)?;
        budget.charge(Cost::IrEdges, types.class_parameters.len() as u64)?;
        types.receiver = Some(intern(&mut types, owner, budget)?);
    }
    let descriptor = descriptor_facts(&identity.descriptor.0, DescriptorKind::Method)?;
    let Some(slots) = jarde_jvm::method_ir::parameter_positions(&descriptor, is_static) else {
        return Ok(DependencyResult::Unknown);
    };
    if slots.len() != syntax.parameters.len() {
        return Ok(DependencyResult::Unknown);
    }
    for (slot, ty) in slots.into_iter().zip(&syntax.parameters) {
        let node = match bind_declared_type(
            &mut types,
            ty,
            &header.loader,
            &variables,
            headers,
            budget,
        )? {
            DependencyResult::Found(node) => node,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        budget.charge(Cost::IrItems, 1)?;
        types.parameters.push((slot, node));
    }
    if let Some(ty) = &syntax.result {
        types.result = Some(
            match bind_declared_type(&mut types, ty, &header.loader, &variables, headers, budget)? {
                DependencyResult::Found(node) => node,
                DependencyResult::Missing => return Ok(DependencyResult::Missing),
                DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
                DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
            },
        );
    }
    types.erased_result = match bind_erased_member_types(
        &mut types,
        &identity.descriptor.0,
        false,
        &header.loader,
        headers,
        budget,
    )? {
        DependencyResult::Found((_, result)) => result,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    Ok(DependencyResult::Found(types))
}

fn propagate_values(
    types: &DeclaredGenericTypes,
    ssa: &jarde_jvm::method_ir::SsaTable,
    flows: &crate::assignability::ReferenceBounds,
    seeds: &BTreeMap<jarde_jvm::method_ir::ValueId, BTreeSet<usize>>,
    budget: &mut Budget,
) -> Result<BTreeMap<jarde_jvm::method_ir::ValueId, BTreeSet<usize>>> {
    use jarde_jvm::method_ir::{Value, ValueId};
    let mut values = BTreeMap::<ValueId, BTreeSet<usize>>::new();
    let mut rooted = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    let mut readers = BTreeMap::<ValueId, Vec<(ValueId, u8)>>::new();
    for (id, value) in ssa.values_with_ids() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if !matches!(value.ty(), Value::Ref(_) | Value::Null) {
            continue;
        }
        budget.charge(Cost::IrItems, 1)?;
        if let Some(seed) = seeds.get(&id) {
            budget.charge(Cost::IrItems, seed.len() as u64)?;
            values.insert(id, seed.clone());
            rooted.insert(id);
        } else {
            values.insert(id, BTreeSet::new());
            if flows.parents_of(id).is_empty() {
                blocked.insert(id);
            }
        }
        for (parent, projection) in flows.parents_of(id) {
            budget.charge(Cost::IrEdges, 1)?;
            budget.charge(Cost::IrItems, 1)?;
            readers.entry(*parent).or_default().push((id, *projection));
        }
    }
    for (parent, children) in &readers {
        if !values.contains_key(parent) {
            for (child, _) in children {
                blocked.insert(*child);
            }
        }
    }
    budget.charge(Cost::IrItems, 2 * values.len() as u64)?;
    let mut pending: VecDeque<_> = values.keys().copied().collect();
    let mut queued: BTreeSet<_> = values.keys().copied().collect();
    while let Some(value) = pending.pop_front() {
        queued.remove(&value);
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        budget.charge(Cost::IrItems, values[&value].len() as u64)?;
        let source = values[&value].clone();
        for (child, projection) in readers.get(&value).into_iter().flatten() {
            budget.poll()?;
            budget.charge(Cost::AnalysisSteps, 1)?;
            let mut changed = false;
            if rooted.contains(&value) {
                changed |= rooted.insert(*child);
            }
            if blocked.contains(&value) {
                changed |= blocked.insert(*child);
            }
            for node in &source {
                budget.charge(Cost::AnalysisSteps, 1)?;
                let projected = if *projection == 0 {
                    Some(*node)
                } else {
                    match types.types.get(*node) {
                        Some(Ty::Array(component)) if *projection == 1 => Some(*component),
                        _ => None,
                    }
                };
                let Some(node) = projected else {
                    changed |= blocked.insert(*child);
                    continue;
                };
                let target = values
                    .get_mut(child)
                    .expect("SSA reference dependency exists");
                if !target.contains(&node) {
                    budget.charge(Cost::IrItems, 1)?;
                    target.insert(node);
                    changed = true;
                }
            }
            if changed && queued.insert(*child) {
                budget.charge(Cost::IrItems, 1)?;
                pending.push_back(*child);
            }
        }
    }
    values.retain(|value, _| rooted.contains(value) && !blocked.contains(value));
    Ok(values)
}

fn runtime_type<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    raw: &[u8],
    loader: &LoaderId,
    class_operand: bool,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<usize>, H::Error> {
    let syntax = if class_operand && raw.first() != Some(&b'[') {
        budget.charge(Cost::IrItems, 2)?;
        SignatureType::Class(ClassType {
            segments: vec![jarde_reader::signature::ClassTypeSegment {
                binary_name: raw.to_vec(),
                arguments: Vec::new(),
            }],
        })
    } else {
        match jarde_reader::signature::parse_field_signature(raw, budget) {
            Ok(signature) => signature.ty,
            Err(
                error @ (jarde_reader::error::Error::BudgetExceeded { .. }
                | jarde_reader::error::Error::Cancelled { .. }),
            ) => return Err(error.into()),
            Err(_) => return Ok(DependencyResult::Unknown),
        }
    };
    bind_declared_type(types, &syntax, loader, &[], headers, budget)
}

fn runtime_erasure<H: RecoveryHeaders>(
    types: &mut DeclaredGenericTypes,
    node: usize,
    headers: &mut H,
    budget: &mut Budget,
    depth: u64,
) -> std::result::Result<DependencyResult<usize>, H::Error> {
    budget.poll()?;
    budget.observe_dependency_depth(depth)?;
    budget.charge(Cost::AnalysisSteps, 1)?;
    match types.types.get(node) {
        Some(Ty::Base(_)) => Ok(DependencyResult::Found(node)),
        Some(Ty::Reference {
            declaration,
            arguments,
        }) => {
            if arguments.is_empty() {
                return Ok(DependencyResult::Found(node));
            }
            let ty = Ty::Reference {
                declaration: declaration.clone(),
                arguments: Vec::new(),
            };
            Ok(DependencyResult::Found(intern(types, ty, budget)?))
        }
        Some(Ty::Array(component)) => {
            let component = *component;
            let erased = match runtime_erasure(types, component, headers, budget, depth + 1)? {
                DependencyResult::Found(erased) => erased,
                _ => return Ok(DependencyResult::Unknown),
            };
            budget.charge(Cost::IrEdges, 1)?;
            Ok(DependencyResult::Found(intern(
                types,
                Ty::Array(erased),
                budget,
            )?))
        }
        Some(Ty::Variable {
            loader, erasure, ..
        }) => {
            let (loader, erasure) = (loader.clone(), erasure.clone());
            runtime_type(types, &erasure.0, &loader, false, headers, budget)
        }
        None => Ok(DependencyResult::Unknown),
    }
}

fn runtime_widens<H: RecoveryHeaders>(
    types: &DeclaredGenericTypes,
    source: usize,
    target: usize,
    headers: &mut H,
    budget: &mut Budget,
    depth: u64,
) -> std::result::Result<bool, H::Error> {
    budget.poll()?;
    budget.observe_dependency_depth(depth)?;
    budget.charge(Cost::AnalysisSteps, 1)?;
    if source == target {
        return Ok(true);
    }
    match (types.types.get(source), types.types.get(target)) {
        (
            Some(Ty::Reference {
                declaration: from, ..
            }),
            Some(Ty::Reference {
                declaration: to, ..
            }),
        ) => crate::source_proof::selected_header_widens(from, to, headers, budget),
        (Some(Ty::Array(from)), Some(Ty::Array(to))) => {
            if matches!(types.types.get(*from), Some(Ty::Base(_)))
                || matches!(types.types.get(*to), Some(Ty::Base(_)))
            {
                return Ok(from == to);
            }
            runtime_widens(types, *from, *to, headers, budget, depth + 1)
        }
        (Some(Ty::Array(_)), Some(Ty::Reference { .. })) => {
            let (Some(from), Some(to)) = (
                erased_type(types, source, budget)?,
                erased_type(types, target, budget)?,
            ) else {
                return Ok(false);
            };
            Ok(crate::assignability::reference_intrinsically_assignable(
                from.spell(),
                to.spell(),
            ))
        }
        _ => Ok(false),
    }
}

/// A source cast may be added only when every original runtime producer already fits its
/// erasure. Signature substitution alone never supplies this proof.
pub fn proved_runtime_upcast(
    types: &DeclaredGenericTypes,
    value_index: usize,
    target: usize,
    budget: &mut Budget,
) -> Result<bool> {
    budget.poll()?;
    let Some(Some(bounds)) = types.runtime_values.get(value_index) else {
        return Ok(false);
    };
    for bound in bounds {
        let mut proved = false;
        for pair in &types.runtime_upcasts {
            budget.charge(Cost::AnalysisSteps, 1)?;
            if pair == &(*bound, target) {
                proved = true;
                break;
            }
        }
        if !proved {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Source conversion may express an unchecked raw application only at an already-declared
/// consumer. The selected hierarchy must actually contain the raw target application; a
/// different nonempty argument list never becomes raw merely to make the source compile.
pub(crate) fn proved_source_conversion(
    types: &DeclaredGenericTypes,
    mut source: usize,
    mut target: usize,
    budget: &mut Budget,
) -> Result<bool> {
    if proved_assignment(types, source, target, budget)? {
        return Ok(true);
    }
    let mut depth = 0;
    loop {
        budget.poll()?;
        budget.observe_dependency_depth(depth)?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        match (types.types.get(source), types.types.get(target)) {
            (Some(Ty::Array(from)), Some(Ty::Array(to))) => {
                source = *from;
                target = *to;
                depth += 1;
            }
            (
                Some(Ty::Reference {
                    declaration: from,
                    arguments: args,
                }),
                Some(Ty::Reference {
                    declaration: to,
                    arguments,
                }),
            ) if !arguments.is_empty() => {
                if from == to && args.is_empty() {
                    return Ok(true);
                }
                for (start, ancestor) in &types.relations {
                    budget.charge(Cost::AnalysisSteps, 1)?;
                    if *start == source
                        && matches!(types.types.get(*ancestor), Some(Ty::Reference { declaration, arguments }) if declaration == to && arguments.is_empty())
                    {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            _ => return Ok(false),
        }
    }
}

/// Adding a source cast needs a declared assignment/unchecked raw conversion and absence of
/// any new runtime type check. Unknown producers cannot manufacture a generic application.
pub(crate) fn proved_declared_conversion(
    types: &DeclaredGenericTypes,
    value_index: usize,
    target: usize,
    budget: &mut Budget,
) -> Result<bool> {
    let Some(Some(bounds)) = types.values.get(value_index) else {
        return Ok(false);
    };
    for source in bounds {
        if !proved_source_conversion(types, *source, target, budget)? {
            return Ok(false);
        }
    }
    proved_runtime_upcast(types, value_index, target, budget)
}

/// Decide whether this method has a declared generic producer or a live reference member
/// position to resolve. Primitive-only bodies and bare no-argument constructor prologues have
/// neither; requesting their generic hierarchy would spend Header quota for no source decision.
pub(crate) fn needs_declared_value_types<'a>(
    ir: &jarde_jvm::method_ir::MethodIr,
    mut known_header: impl FnMut(&[u8]) -> Option<&'a ReferenceClassHeader>,
    budget: &mut Budget,
) -> Result<bool> {
    use jarde_reader::classfile::{CpEntryKind, DescriptorKind, cp_entry, descriptor_facts};
    budget.poll()?;
    let Some(declaration) = ir.declaration() else {
        return Ok(false);
    };
    let Some(methods) = ir.class_methods() else {
        return Ok(true);
    };
    for method in methods {
        budget.charge(Cost::AnalysisSteps, 1)?;
        if method.name.raw() == declaration.name()
            && method.descriptor.raw() == declaration.descriptor()
            && method
                .attributes
                .iter()
                .any(|attribute| attribute.name.raw().0 == b"Signature")
        {
            return Ok(true);
        }
    }
    if declaration.access_flags() & crate::facts::ACC_STATIC == 0
        && ir.class_attributes().is_some_and(|attributes| {
            attributes
                .iter()
                .any(|attribute| attribute.name.raw().0 == b"Signature")
        })
    {
        return Ok(true);
    }
    let Some(code) = ir.code() else {
        return Ok(false);
    };
    for instruction in &code.instructions {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        let Some(index) = instruction.constant_pool_index else {
            continue;
        };
        let Ok(entry) = cp_entry(ir.constant_pool(), index) else {
            return Ok(true);
        };
        let (owner, name, descriptor, kind) = match &entry.kind {
            CpEntryKind::FieldRef {
                owner,
                name,
                descriptor,
                ..
            } => (owner, name, descriptor, DescriptorKind::Field),
            CpEntryKind::MethodRef {
                owner,
                name,
                descriptor,
                ..
            }
            | CpEntryKind::InterfaceMethodRef {
                owner,
                name,
                descriptor,
                ..
            } => (owner, name, descriptor, DescriptorKind::Method),
            _ => continue,
        };
        if let Some(header) = known_header(&owner.0)
            && let Some(signatures) = &header.generic_signatures
        {
            let members = if kind == DescriptorKind::Field {
                &header.fields
            } else {
                &header.methods
            };
            let mut direct = members.iter().enumerate().filter(|(_, member)| {
                member.name.raw() == name && member.descriptor.raw() == descriptor
            });
            if let Some((index, _)) = direct.next()
                && direct.next().is_none()
            {
                let absent = if kind == DescriptorKind::Field {
                    signatures.fields.get(index).is_some_and(Option::is_none)
                } else {
                    signatures.methods.get(index).is_some_and(Option::is_none)
                };
                // This suppresses only an optional generic proof. It grants no member binding:
                // existing raw recovery keeps its own accessibility and resolver decisions.
                if absent {
                    continue;
                }
            }
        }
        budget.charge(Cost::AnalysisSteps, descriptor.0.len() as u64)?;
        let Ok(facts) = descriptor_facts(&descriptor.0, kind) else {
            return Ok(true);
        };
        if facts
            .components()
            .any(|component| component.is_array() || component.object_name().is_some())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Propagate declared producers over the existing SSA copy/phi/array graph. A producer is added
/// only after every possible receiver is known and instantiates the same resolved declaration.
/// Unknown leaves and rootless cycles remain unknown; null never invents a type application.
pub fn declared_value_types<H: RecoveryHeaders>(
    ir: &jarde_jvm::method_ir::MethodIr,
    headers: &mut H,
    budget: &mut Budget,
) -> std::result::Result<DependencyResult<DeclaredGenericTypes>, H::Error> {
    use crate::facts::{FieldAccess, InvokeKind, Operation};
    use jarde_jvm::{
        method_ir::{Definition, RefType, Slot, Value},
        resolver::ReferenceUse,
    };
    let mut types = match declared_method_types(ir, headers, budget)? {
        DependencyResult::Found(types) => types,
        DependencyResult::Missing => return Ok(DependencyResult::Missing),
        DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
        DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
    };
    let (Some(ssa), Some(code)) = (ir.ssa(), ir.code()) else {
        return Ok(DependencyResult::Unknown);
    };
    let operations = crate::decode::Operations::of(code, ir.constant_pool());
    let has_receiver = types.receiver.is_some();
    let flows = crate::assignability::reference_bounds(ssa, &operations, has_receiver, budget)?;
    let loader = types
        .declaration
        .as_ref()
        .expect("the bound method has its selected declaration")
        .loader
        .clone();
    let mut seeds = BTreeMap::new();
    for (id, value) in ssa.values_with_ids() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if !flows.parents_of(id).is_empty() {
            continue;
        }
        let mut seed = None;
        match value.def() {
            Definition::Entry {
                slot: Slot::Local(slot),
                ..
            } => {
                seed = if *slot == 0 && has_receiver {
                    types.receiver
                } else {
                    types
                        .parameters
                        .iter()
                        .find_map(|(position, ty)| (*position == *slot).then_some(*ty))
                };
            }
            Definition::Instruction { bci, .. } => {
                let raw = match operations.get(*bci) {
                    Some(Operation::CheckCast { ty }) => Some(ty.0.clone()),
                    Some(Operation::Invoke(target)) if target.raw_name().0 == b"<init>" => {
                        match value.ty() {
                            Value::Ref(RefType::Named { name, .. }) => Some(name.clone()),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(raw) = raw {
                    let descriptor = if raw.first() == Some(&b'[') {
                        raw
                    } else {
                        let mut descriptor = vec![b'L'];
                        descriptor.extend_from_slice(&raw);
                        descriptor.push(b';');
                        descriptor
                    };
                    let syntax =
                        jarde_reader::signature::parse_field_signature(&descriptor, budget)?;
                    if let DependencyResult::Found(ty) =
                        bind_declared_type(&mut types, &syntax.ty, &loader, &[], headers, budget)?
                    {
                        seed = Some(ty);
                    }
                }
                if matches!(value.ty(), Value::Null) {
                    budget.charge(Cost::IrItems, 1)?;
                    seeds.insert(id, BTreeSet::new());
                }
            }
            _ => {}
        }
        if let Some(seed) = seed {
            budget.charge(Cost::IrItems, 2)?;
            seeds.insert(id, BTreeSet::from([seed]));
        }
    }
    let mut resolved = BTreeMap::<_, ResolvedMemberRef>::new();
    budget.charge(Cost::IrItems, seeds.len() as u64 * 2)?;
    let base_seeds = seeds.clone();
    let values = loop {
        let values = propagate_values(&types, ssa, &flows, &seeds, budget)?;
        budget.charge(Cost::IrItems, base_seeds.len() as u64 * 2)?;
        let mut next_seeds = base_seeds.clone();
        // A raw receiver can acquire proved arguments after an upstream physical cast or
        // member result is bound. Recompute consumers from that iteration's complete inputs;
        // retaining the first successful raw instantiation would freeze a stale result type.
        types.members.clear();
        types.unique_calls.clear();
        types.casts.clear();
        for block in ssa.blocks() {
            for instruction in block.instructions() {
                budget.poll()?;
                budget.charge(Cost::AnalysisSteps, 1)?;
                let key = (block.block().clone(), instruction.bci());
                let bci = instruction.bci();
                if matches!(operations.get(bci), Some(Operation::CheckCast { .. })) {
                    let output = instruction.writes().iter().find_map(|(slot, output)| {
                        matches!(slot, Slot::Stack(_)).then_some(*output)
                    });
                    let target =
                        output
                            .and_then(|output| base_seeds.get(&output))
                            .and_then(|nodes| {
                                if nodes.len() != 1 {
                                    return None;
                                }
                                match &types.types[*nodes.first()?] {
                                    Ty::Reference { declaration, .. } => Some(declaration.clone()),
                                    _ => None,
                                }
                            });
                    let input = instruction
                        .reads()
                        .iter()
                        .find_map(|(slot, input)| matches!(slot, Slot::Stack(_)).then_some(*input));
                    if let (Some(output), Some(target), Some(inputs)) =
                        (output, target, input.and_then(|input| values.get(&input)))
                    {
                        let mut application = None;
                        let mut complete = !inputs.is_empty();
                        for input in inputs {
                            let next = match declared_supertype(
                                &mut types, *input, &target, headers, budget,
                            )? {
                                DependencyResult::Found(next) => next,
                                _ => {
                                    complete = false;
                                    break;
                                }
                            };
                            if application.is_some_and(|previous| previous != next) {
                                complete = false;
                                break;
                            }
                            application = Some(next);
                        }
                        if complete
                            && let Some(application) = application
                            && matches!(&types.types[application], Ty::Reference { arguments, .. } if !arguments.is_empty())
                        {
                            budget.charge(Cost::IrItems, 3 + block.block().path().len() as u64)?;
                            next_seeds.insert(output, BTreeSet::from([application]));
                            types.casts.push((block.block().clone(), bci, application));
                        }
                    }
                    continue;
                }
                let (symbol, use_kind, is_static, is_this_init) = match operations.get(bci) {
                    Some(Operation::Field {
                        access,
                        is_static,
                        owner,
                        name,
                        descriptor,
                    }) => (
                        SymbolRef::Field {
                            owner: owner.clone(),
                            name: name.clone(),
                            descriptor: descriptor.clone(),
                        },
                        if *access == FieldAccess::Read {
                            ReferenceUse::FieldRead
                        } else {
                            ReferenceUse::FieldWrite
                        },
                        *is_static,
                        false,
                    ),
                    Some(Operation::Invoke(target)) if target.raw_name().0 != b"<init>" => (
                        SymbolRef::Method {
                            owner: target.raw_owner().clone(),
                            name: target.raw_name().clone(),
                            descriptor: target.raw_descriptor().clone(),
                        },
                        match target.kind() {
                            InvokeKind::Static => ReferenceUse::InvokeStatic,
                            InvokeKind::Special => ReferenceUse::InvokeSpecial,
                            InvokeKind::Virtual => ReferenceUse::InvokeVirtual,
                            InvokeKind::Interface => ReferenceUse::InvokeInterface,
                        },
                        target.kind() == InvokeKind::Static,
                        false,
                    ),
                    Some(Operation::Invoke(target))
                        if target.kind() == InvokeKind::Special
                            && target.raw_name().0 == b"<init>" =>
                    {
                        (
                            SymbolRef::Method {
                                owner: target.raw_owner().clone(),
                                name: target.raw_name().clone(),
                                descriptor: target.raw_descriptor().clone(),
                            },
                            ReferenceUse::InvokeSpecial,
                            false,
                            true,
                        )
                    }
                    _ => continue,
                };
                let this_init_application;
                let receiver = if is_static {
                    None
                } else {
                    let value = instruction
                        .reads()
                        .iter()
                        .filter_map(|(slot, value)| match slot {
                            Slot::Stack(depth) => Some((*depth, *value)),
                            _ => None,
                        })
                        .min_by_key(|(depth, _)| *depth)
                        .map(|(_, value)| value);
                    if is_this_init {
                        // Admit `super(...)`/`this(...)` only on `Value::UninitializedThis` with a
                        // bound `types.receiver`; `new Foo(...)` carries `Value::Uninitialized { bci }`
                        // and must stay excluded.
                        let Some(receiver_value) = value else {
                            continue;
                        };
                        if !matches!(ssa.value(receiver_value).ty(), Value::UninitializedThis) {
                            continue;
                        }
                        let Some(this_node) = types.receiver else {
                            continue;
                        };
                        this_init_application = BTreeSet::from([this_node]);
                        Some(&this_init_application)
                    } else {
                        let Some(nodes) = value
                            .and_then(|value| values.get(&value))
                            .filter(|nodes| !nodes.is_empty())
                        else {
                            continue;
                        };
                        Some(nodes)
                    }
                };
                let declaration = if let Some(declaration) = resolved.get(&key) {
                    declaration.clone()
                } else {
                    let declaration = match headers.resolve_member(&symbol, use_kind, budget)? {
                        DependencyResult::Found(declaration) => declaration,
                        DependencyResult::Missing
                        | DependencyResult::Ambiguous
                        | DependencyResult::Unknown => continue,
                    };
                    budget.charge(Cost::IrItems, 1)?;
                    resolved.insert(key.clone(), declaration.clone());
                    declaration
                };
                let mut member = None;
                let mut complete = true;
                let static_application;
                let applications = if let Some(receiver) = receiver {
                    receiver
                } else {
                    // A static member uses its actual declaring definition, with no receiver
                    // substitutions. Its own method binders remain outside this finite domain.
                    let owner = match &declaration.member {
                        SymbolRef::Field { owner, .. } | SymbolRef::Method { owner, .. } => {
                            owner.clone()
                        }
                        _ => continue,
                    };
                    let application = intern(
                        &mut types,
                        Ty::Reference {
                            declaration: ResolvedMemberRef {
                                loader: declaration.loader.clone(),
                                definition: declaration.definition.clone(),
                                member: SymbolRef::Class { owner },
                            },
                            arguments: Vec::new(),
                        },
                        budget,
                    )?;
                    static_application = BTreeSet::from([application]);
                    &static_application
                };
                for receiver in applications {
                    let candidate = match declared_member_types(
                        &mut types,
                        *receiver,
                        &declaration,
                        bci,
                        headers,
                        budget,
                    )? {
                        DependencyResult::Found(candidate) => candidate,
                        DependencyResult::Missing
                        | DependencyResult::Ambiguous
                        | DependencyResult::Unknown => {
                            complete = false;
                            break;
                        }
                    };
                    if member
                        .as_ref()
                        .is_some_and(|previous| previous != &candidate)
                    {
                        complete = false;
                        break;
                    }
                    member = Some(candidate);
                }
                if !complete {
                    continue;
                }
                let Some(member) = member else {
                    continue;
                };
                if let DeclaredGenericMemberTypes::Method {
                    declaration,
                    application,
                    ..
                } = &member
                    && let Some(Operation::Invoke(target)) = operations.get(bci)
                    && let SymbolRef::Method {
                        descriptor: physical,
                        ..
                    } = &declaration.member
                    && let SymbolRef::Method {
                        descriptor: invoke_descriptor,
                        ..
                    } = &symbol
                    && physical == invoke_descriptor
                    && let Some(arguments) = invoke_argument_types(
                        InvokeTypingContext {
                            ssa,
                            operations: &operations,
                            values: &values,
                        },
                        instruction,
                        &invoke_descriptor.0,
                        is_static,
                        &mut types,
                        budget,
                    )?
                    && let Some(lookup_application) = call_lookup_application(
                        &mut types,
                        target,
                        *application,
                        applications,
                        headers,
                        budget,
                    )?
                    && let DependencyResult::Found(Some(plan)) = plan_declared_call_binding(
                        &mut types,
                        &member,
                        lookup_application,
                        &arguments,
                        headers,
                        budget,
                    )?
                {
                    budget.charge(Cost::IrItems, 1 + block.block().path().len() as u64)?;
                    types.unique_calls.push(DeclaredCallBinding {
                        block: block.block().clone(),
                        bci,
                        lookup_application,
                        arguments: plan,
                    });
                }
                let result = match &member {
                    DeclaredGenericMemberTypes::Field { ty, .. }
                        if use_kind == ReferenceUse::FieldRead =>
                    {
                        Some(*ty)
                    }
                    DeclaredGenericMemberTypes::Method { result, .. } => *result,
                    _ => None,
                };
                if let Some(result) = result {
                    for (slot, output) in instruction.writes() {
                        if matches!(slot, Slot::Stack(_))
                            && matches!(ssa.value(*output).ty(), Value::Ref(_))
                        {
                            budget.charge(Cost::IrItems, 2)?;
                            next_seeds.insert(*output, BTreeSet::from([result]));
                        }
                    }
                }
                budget.charge(Cost::IrItems, 2)?;
                budget.charge(Cost::IrItems, block.block().path().len() as u64)?;
                types.members.push((block.block().clone(), member));
            }
        }
        if next_seeds == seeds {
            break values;
        }
        seeds = next_seeds;
    };
    budget.charge(Cost::IrItems, ssa.values().len() as u64)?;
    for (id, _) in ssa.values_with_ids() {
        let value = values
            .get(&id)
            .map(|types| types.iter().copied().collect::<Vec<_>>());
        budget.charge(
            Cost::IrItems,
            value.as_ref().map_or(0, |types| types.len()) as u64,
        )?;
        types.values.push(value);
    }
    let mut runtime_seeds = BTreeMap::new();
    for (id, value) in ssa.values_with_ids() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if !flows.parents_of(id).is_empty() {
            continue;
        }
        if matches!(value.ty(), Value::Null) {
            budget.charge(Cost::IrItems, 1)?;
            runtime_seeds.insert(id, BTreeSet::new());
        } else if let Some((raw, loader, class_operand)) =
            crate::assignability::named_reference_type(value, &operations, has_receiver)
            && let DependencyResult::Found(node) =
                runtime_type(&mut types, raw, loader, class_operand, headers, budget)?
        {
            budget.charge(Cost::IrItems, 2)?;
            runtime_seeds.insert(id, BTreeSet::from([node]));
        }
    }
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            for (owner, member) in &types.members {
                budget.poll()?;
                budget.charge(Cost::AnalysisSteps, 1)?;
                if owner != block.block() {
                    continue;
                }
                let (at, result) = match member {
                    DeclaredGenericMemberTypes::Field { bci, erased_ty, .. } => {
                        (*bci, Some(*erased_ty))
                    }
                    DeclaredGenericMemberTypes::Method {
                        bci, erased_result, ..
                    } => (*bci, *erased_result),
                };
                if at != instruction.bci() {
                    continue;
                }
                if let Some(result) = result {
                    for (slot, output) in instruction.writes() {
                        if matches!(slot, Slot::Stack(_))
                            && matches!(ssa.value(*output).ty(), Value::Ref(_))
                        {
                            budget.charge(Cost::IrItems, 2)?;
                            runtime_seeds.insert(*output, BTreeSet::from([result]));
                        }
                    }
                }
                break;
            }
        }
    }
    let runtime_values = propagate_values(&types, ssa, &flows, &runtime_seeds, budget)?;
    budget.charge(Cost::IrItems, ssa.values().len() as u64)?;
    for (id, _) in ssa.values_with_ids() {
        let value = runtime_values
            .get(&id)
            .map(|nodes| nodes.iter().copied().collect::<Vec<_>>());
        budget.charge(Cost::IrItems, value.as_ref().map_or(0, Vec::len) as u64)?;
        types.runtime_values.push(value);
    }
    let mut wanted = BTreeSet::new();
    for (_, member) in &types.members {
        match member {
            DeclaredGenericMemberTypes::Field {
                application,
                ty,
                erased_ty,
                ..
            } => {
                wanted.insert(*application);
                wanted.insert(*ty);
                wanted.insert(*erased_ty);
            }
            DeclaredGenericMemberTypes::Method {
                application,
                parameters,
                erased_parameters,
                ..
            } => {
                wanted.insert(*application);
                wanted.extend(parameters.iter().copied());
                wanted.extend(erased_parameters.iter().copied());
            }
        }
    }
    wanted.extend(
        types
            .unique_calls
            .iter()
            .map(|call| call.lookup_application),
    );
    wanted.extend(types.result);
    wanted.extend(types.erased_result);
    wanted.extend(types.parameters.iter().map(|(_, node)| *node));
    budget.charge(Cost::IrItems, wanted.len() as u64)?;
    let mut array_components: Vec<_> = wanted.iter().copied().collect();
    while let Some(node) = array_components.pop() {
        budget.poll()?;
        budget.charge(Cost::AnalysisSteps, 1)?;
        if let Ty::Array(component) = types.types[node]
            && wanted.insert(component)
        {
            budget.charge(Cost::IrItems, 2)?;
            array_components.push(component);
        }
    }
    budget.charge(Cost::IrItems, wanted.len() as u64)?;
    let mut erasures = Vec::new();
    for target in wanted {
        if let DependencyResult::Found(erasure) =
            runtime_erasure(&mut types, target, headers, budget, 0)?
        {
            budget.charge(Cost::IrItems, 1)?;
            erasures.push((target, erasure));
        }
    }
    let mut sources = BTreeSet::new();
    for nodes in runtime_values.values() {
        sources.extend(nodes.iter().copied());
    }
    budget.charge(Cost::IrItems, sources.len() as u64)?;
    for source in sources {
        for (target, erasure) in &erasures {
            if runtime_widens(&types, source, *erasure, headers, budget, 0)? {
                budget.charge(Cost::IrItems, 1)?;
                budget.charge(Cost::IrEdges, 1)?;
                types.runtime_upcasts.push((source, *target));
            }
        }
    }
    prove_declared_relations(&mut types, headers, budget)?;
    // Coherent head fallback: a refused inherited consumer on a parameterized application
    // whose erased spelling cannot re-select the physical invoke under the same substituted
    // hierarchy. Publishing the parameterized class header beside such a degraded body would
    // not compile, so the class head must drop the parameterization.
    if let Some(receiver) = types.receiver {
        for (owner, member) in types.members.clone() {
            let DeclaredGenericMemberTypes::Method {
                application,
                bci,
                erased_parameters,
                ..
            } = &member
            else {
                continue;
            };
            if types
                .unique_calls
                .iter()
                .any(|call| call.block == owner && call.bci == *bci)
            {
                continue;
            }
            let inherited =
                receiver == *application || types.relations.contains(&(receiver, *application));
            if !inherited {
                continue;
            }
            budget.poll()?;
            if !has_source_arguments(&types, *application, budget)? {
                continue;
            }
            // The degraded emitter uses descriptor types. Recheck that spelling as-is;
            // a possible adaptation of those types would not make the raw body coherent.
            if !matches!(
                declared_call_binding(
                    &mut types,
                    &member,
                    Some(erased_parameters),
                    headers,
                    budget,
                )?,
                DependencyResult::Found(true)
            ) {
                types.raw_header_fallback = true;
            }
        }
        // The stored operand of every instance field write, keyed by its own BCI, so the
        // member walk below stays a single pass without reopening any instruction twice.
        let mut writes = BTreeMap::<u32, jarde_jvm::method_ir::ValueId>::new();
        for block in ssa.blocks() {
            for instruction in block.instructions() {
                if !matches!(
                    operations.get(instruction.bci()),
                    Some(Operation::Field {
                        access: FieldAccess::Write,
                        is_static: false,
                        ..
                    })
                ) {
                    continue;
                }
                // A putfield's operand stack holds the receiver below the stored value, the
                // same ordering the receiver seed extraction already relies on.
                if let Some((_, stored)) = instruction
                    .reads()
                    .iter()
                    .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                    .max_by_key(|(slot, _)| match slot {
                        Slot::Stack(depth) => *depth,
                        _ => 0,
                    })
                {
                    writes.insert(instruction.bci(), *stored);
                }
            }
        }
        for (_, member) in types.members.clone() {
            let DeclaredGenericMemberTypes::Field {
                application,
                bci,
                ty,
                erased_ty,
                ..
            } = &member
            else {
                continue;
            };
            if ty == erased_ty {
                continue;
            }
            let inherited =
                receiver == *application || types.relations.contains(&(receiver, *application));
            if !inherited {
                continue;
            }
            budget.poll()?;
            if !has_source_arguments(&types, *application, budget)? {
                continue;
            }
            let Some(stored) = writes.get(bci) else {
                continue;
            };
            // Only a typed write keeps the substituted field type in the projected source; a
            // degraded body spells the stored value's erased source type instead. When none of
            // the stored value's proved declared types strictly converts to the substituted
            // type, that raw write cannot compile beside the parameterized header.
            budget.charge(Cost::IrItems, 1)?;
            let mut converts = false;
            for node in values.get(stored).into_iter().flatten() {
                if matches!(
                    strict_reference_widening(
                        &mut types,
                        *node,
                        *ty,
                        headers,
                        budget,
                        0,
                        RawApplication::Strict,
                    )?,
                    DependencyResult::Found(true)
                ) {
                    converts = true;
                    break;
                }
            }
            if !converts {
                types.raw_header_fallback = true;
            }
        }
    }
    Ok(DependencyResult::Found(types))
}

#[cfg(test)]
mod declared_call_binding_private_tests {
    use super::*;
    use crate::facts::{ACC_BRIDGE, ACC_PRIVATE, ACC_PUBLIC};
    use crate::source_proof::GenericHeaderSignatures;
    use jarde_reader::budget::Limits;
    use jarde_reader::classfile::{AttributeShell, MemberHeader};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmString, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };
    use std::sync::Arc;

    const CALLER: &[u8] = b"flow/SameClassPrivateCaller";
    const BASE: &[u8] = b"flow/SameClassPrivateBase";

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 18,
            ir_edges: 1 << 18,
            analysis_steps: 1 << 18,
            dependency_depth: 32,
            nested_depth: 32,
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

    fn method(name: &str, descriptor: &str, access_flags: u16) -> MemberHeader {
        MemberHeader {
            name: JvmString::from_unicode(name),
            descriptor: JvmString::from_unicode(descriptor),
            access_flags,
            attributes: Vec::<AttributeShell>::new(),
        }
    }

    fn header(
        loader: &LoaderId,
        definition: PhysicalDefinitionId,
        super_name: Option<&[u8]>,
        methods: Vec<MemberHeader>,
    ) -> ReferenceClassHeader {
        ReferenceClassHeader {
            loader: loader.clone(),
            definition,
            flags: ACC_PUBLIC,
            super_name: super_name.map(Vec::from),
            interfaces: Vec::new(),
            fields: Vec::new(),
            generic_signatures: Some(Arc::new(GenericHeaderSignatures {
                class: None,
                fields: Vec::new(),
                methods: methods.iter().map(|_| None).collect(),
            })),
            methods,
        }
    }

    struct Selected {
        loader: LoaderId,
        headers: BTreeMap<Vec<u8>, ReferenceClassHeader>,
    }

    impl Selected {
        fn new(loader: &LoaderId) -> Self {
            Self {
                loader: loader.clone(),
                headers: BTreeMap::new(),
            }
        }

        fn add(&mut self, owner: &[u8], header: ReferenceClassHeader) {
            self.headers.insert(owner.to_vec(), header);
        }
    }

    impl RecoveryHeaders for Selected {
        type Error = jarde_reader::error::Error;

        fn caller_loader(&self) -> &LoaderId {
            &self.loader
        }

        fn selected_from(
            &mut self,
            initiating_loader: &LoaderId,
            owner: &[u8],
            _budget: &mut Budget,
        ) -> std::result::Result<DependencyResult<ReferenceClassHeader>, Self::Error> {
            Ok(match self.headers.get(owner) {
                Some(header) if &header.loader == initiating_loader => {
                    DependencyResult::Found(header.clone())
                }
                _ => DependencyResult::Unknown,
            })
        }

        fn platform_unprovided(
            &mut self,
            _owner: &[u8],
            _budget: &mut Budget,
        ) -> std::result::Result<bool, Self::Error> {
            Ok(false)
        }
    }

    /// The bound body of `Caller.run()V`, with `Caller` as the current class.
    fn caller_types(loader: &LoaderId, caller: &PhysicalDefinitionId) -> DeclaredGenericTypes {
        DeclaredGenericTypes {
            declaration: Some(ResolvedMemberRef {
                loader: loader.clone(),
                definition: caller.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(CALLER.to_vec()),
                    name: JvmBytes(b"run".to_vec()),
                    descriptor: JvmBytes(b"()V".to_vec()),
                },
            }),
            ..DeclaredGenericTypes::default()
        }
    }

    fn class_node(
        types: &mut DeclaredGenericTypes,
        budget: &mut Budget,
        loader: &LoaderId,
        owner: &[u8],
        definition: &PhysicalDefinitionId,
    ) -> usize {
        intern(
            types,
            Ty::Reference {
                declaration: ResolvedMemberRef {
                    loader: loader.clone(),
                    definition: definition.clone(),
                    member: SymbolRef::Class {
                        owner: JvmBytes(owner.to_vec()),
                    },
                },
                arguments: Vec::new(),
            },
            budget,
        )
        .expect("the application node interns")
    }

    fn method_member(
        loader: &LoaderId,
        owner: &[u8],
        definition: &PhysicalDefinitionId,
        name: &[u8],
        descriptor: &[u8],
        application: usize,
        parameters: Vec<usize>,
    ) -> DeclaredGenericMemberTypes {
        DeclaredGenericMemberTypes::Method {
            bci: 4,
            declaration: ResolvedMemberRef {
                loader: loader.clone(),
                definition: definition.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(owner.to_vec()),
                    name: JvmBytes(name.to_vec()),
                    descriptor: JvmBytes(descriptor.to_vec()),
                },
            },
            application,
            parameters: parameters.clone(),
            erased_parameters: parameters,
            result: None,
            erased_result: None,
            throws: Vec::new(),
        }
    }

    #[test]
    fn accepts_private_same_class_method() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let mut budget = Budget::new(limits());
        let mut types = caller_types(&loader, &caller);
        let application = class_node(&mut types, &mut budget, &loader, CALLER, &caller);
        let int = intern(&mut types, Ty::Base(b'I'), &mut budget).expect("int interns");
        let mut selected = Selected::new(&loader);
        selected.add(
            CALLER,
            header(
                &loader,
                caller.clone(),
                None,
                vec![method("tag", "(I)I", ACC_PRIVATE)],
            ),
        );
        let bound = method_member(
            &loader,
            CALLER,
            &caller,
            b"tag",
            b"(I)I",
            application,
            vec![int],
        );
        assert!(matches!(
            declared_call_binding(&mut types, &bound, Some(&[int]), &mut selected, &mut budget),
            Ok(DependencyResult::Found(true))
        ));
    }

    #[test]
    fn refuses_private_method_of_superclass() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let base = definition("base");
        let mut budget = Budget::new(limits());
        let mut types = caller_types(&loader, &caller);
        let application = class_node(&mut types, &mut budget, &loader, BASE, &base);
        let int = intern(&mut types, Ty::Base(b'I'), &mut budget).expect("int interns");
        let mut selected = Selected::new(&loader);
        selected.add(
            BASE,
            header(
                &loader,
                base.clone(),
                None,
                vec![method("tag", "(I)I", ACC_PRIVATE)],
            ),
        );
        selected.add(
            CALLER,
            header(
                &loader,
                caller.clone(),
                Some(BASE),
                vec![method("tag", "(I)I", ACC_PUBLIC)],
            ),
        );
        let bound = method_member(
            &loader,
            BASE,
            &base,
            b"tag",
            b"(I)I",
            application,
            vec![int],
        );
        assert!(matches!(
            declared_call_binding(&mut types, &bound, Some(&[int]), &mut selected, &mut budget),
            Ok(DependencyResult::Found(false))
        ));
    }

    #[test]
    fn refuses_bridge_candidate() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let mut budget = Budget::new(limits());
        let mut types = caller_types(&loader, &caller);
        let application = class_node(&mut types, &mut budget, &loader, CALLER, &caller);
        let int = intern(&mut types, Ty::Base(b'I'), &mut budget).expect("int interns");
        let mut selected = Selected::new(&loader);
        selected.add(
            CALLER,
            header(
                &loader,
                caller.clone(),
                None,
                vec![method("tag", "(I)I", ACC_PUBLIC | ACC_BRIDGE)],
            ),
        );
        let bound = method_member(
            &loader,
            CALLER,
            &caller,
            b"tag",
            b"(I)I",
            application,
            vec![int],
        );
        assert!(matches!(
            declared_call_binding(&mut types, &bound, Some(&[int]), &mut selected, &mut budget),
            Ok(DependencyResult::Found(false))
        ));
    }

    /// `Caller` declares `tag(Lflow/Arg;)V` (the resolved member) beside `tag(Object;)V`. The
    /// argument is exactly `flow/Arg`, so the original formal is proved, while the competing
    /// formal needs `Arg`'s hierarchy. `bead` controls whether `Arg`'s superclass `flow/Bead`
    /// has a selected header, and `second` appends that primitive position to both overloads.
    fn arg_overload_headers(
        loader: &LoaderId,
        caller: &PhysicalDefinitionId,
        bead: bool,
        second: &str,
    ) -> Selected {
        let arg = definition("arg");
        let object = definition("object");
        let mut arg_header = header(loader, arg.clone(), Some(b"java/lang/Object"), Vec::new());
        arg_header.generic_signatures = Some(Arc::new(GenericHeaderSignatures {
            class: Some((
                jarde_reader::signature::ClassSignature {
                    type_parameters: Vec::new(),
                    superclass: jarde_reader::signature::ClassType {
                        segments: vec![jarde_reader::signature::ClassTypeSegment {
                            binary_name: b"flow/Bead".to_vec(),
                            arguments: Vec::new(),
                        }],
                    },
                    interfaces: Vec::new(),
                },
                jarde_reader::signature::ClassSignatureErasureProof {
                    type_parameters: Vec::new(),
                    superclass: b"flow/Bead".to_vec(),
                    interfaces: Vec::new(),
                },
            )),
            fields: Vec::new(),
            methods: Vec::new(),
        }));
        let mut selected = Selected::new(loader);
        selected.add(b"flow/Arg", arg_header);
        selected.add(
            b"java/lang/Object",
            header(loader, object.clone(), None, Vec::new()),
        );
        selected.add(
            CALLER,
            header(
                loader,
                caller.clone(),
                None,
                vec![
                    method("tag", &format!("(Lflow/Arg;{second})V"), ACC_PUBLIC),
                    method("tag", &format!("(Ljava/lang/Object;{second})V"), ACC_PUBLIC),
                ],
            ),
        );
        if bead {
            selected.add(
                b"flow/Bead",
                header(
                    loader,
                    definition("bead"),
                    Some(b"java/lang/Object"),
                    Vec::new(),
                ),
            );
        }
        selected
    }

    fn arg_overload_binding(
        loader: &LoaderId,
        caller: &PhysicalDefinitionId,
        second: bool,
    ) -> (DeclaredGenericTypes, DeclaredGenericMemberTypes, Vec<usize>) {
        let mut budget = Budget::new(limits());
        let mut types = caller_types(loader, caller);
        let application = class_node(&mut types, &mut budget, loader, CALLER, caller);
        let arg = class_node(
            &mut types,
            &mut budget,
            loader,
            b"flow/Arg",
            &definition("arg"),
        );
        let mut arguments = vec![arg];
        if second {
            arguments.push(intern(&mut types, Ty::Base(b'I'), &mut budget).expect("int interns"));
        }
        let bound = method_member(
            loader,
            CALLER,
            caller,
            b"tag",
            if second {
                b"(Lflow/Arg;I)V"
            } else {
                b"(Lflow/Arg;)V"
            },
            application,
            arguments.clone(),
        );
        (types, bound, arguments)
    }

    /// The competing `tag(Object)` is applicable as far as proved, and only `Arg`'s missing
    /// super chain leaves that unrefuted: the original must not be asserted as the unique winner.
    #[test]
    fn unproved_competing_applicability_does_not_assert_original() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let (mut types, bound, arguments) = arg_overload_binding(&loader, &caller, false);
        let mut budget = Budget::new(limits());
        let mut selected = arg_overload_headers(&loader, &caller, false, "");
        assert!(matches!(
            declared_call_binding(
                &mut types,
                &bound,
                Some(&arguments),
                &mut selected,
                &mut budget
            ),
            Ok(DependencyResult::Unknown)
        ));
    }

    /// With `Arg -> Bead -> Object` selected, the competing overload is proved applicable and
    /// strictly less specific, so the original stays the proved unique winner.
    #[test]
    fn complete_hierarchy_keeps_original_unique_winner() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let (mut types, bound, arguments) = arg_overload_binding(&loader, &caller, false);
        let mut budget = Budget::new(limits());
        let mut selected = arg_overload_headers(&loader, &caller, true, "");
        assert!(matches!(
            declared_call_binding(
                &mut types,
                &bound,
                Some(&arguments),
                &mut selected,
                &mut budget
            ),
            Ok(DependencyResult::Found(true))
        ));
    }

    /// `(Arg,I)` against `(Object,I)`: the `int` position converts both ways, and the
    /// refuted `Object -> Arg` reverse position alone proves strictness.
    #[test]
    fn one_refuted_reverse_position_proves_multiargument_strictness() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let (mut types, bound, arguments) = arg_overload_binding(&loader, &caller, true);
        let mut budget = Budget::new(limits());
        let mut selected = arg_overload_headers(&loader, &caller, true, "I");
        assert!(matches!(
            declared_call_binding(
                &mut types,
                &bound,
                Some(&arguments),
                &mut selected,
                &mut budget
            ),
            Ok(DependencyResult::Found(true))
        ));
    }

    /// A private superclass overload must stay out of phase-1 competition even though the
    /// invoked member itself belongs to the current class: it is neither inherited nor
    /// accessible, so a same-arity sibling that is strictly more specific must not steal or
    /// block the selection.
    #[test]
    fn private_superclass_overload_stays_out_of_competition() {
        let loader = LoaderId("test-loader".to_owned());
        let caller = definition("caller");
        let base = definition("base");
        let object = definition("object");
        let string = definition("string");
        let mut budget = Budget::new(limits());
        let mut types = caller_types(&loader, &caller);
        let application = class_node(&mut types, &mut budget, &loader, CALLER, &caller);
        let object_node = class_node(
            &mut types,
            &mut budget,
            &loader,
            b"java/lang/Object",
            &object,
        );
        let string_node = class_node(
            &mut types,
            &mut budget,
            &loader,
            b"java/lang/String",
            &string,
        );
        let mut selected = Selected::new(&loader);
        selected.add(
            CALLER,
            header(
                &loader,
                caller.clone(),
                Some(BASE),
                vec![method(
                    "tag",
                    "(Ljava/lang/Object;)Ljava/lang/Object;",
                    ACC_PRIVATE,
                )],
            ),
        );
        selected.add(
            BASE,
            header(
                &loader,
                base.clone(),
                None,
                vec![method(
                    "tag",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    ACC_PRIVATE,
                )],
            ),
        );
        selected.add(
            b"java/lang/String",
            header(
                &loader,
                string.clone(),
                Some(b"java/lang/Object"),
                Vec::new(),
            ),
        );
        selected.add(
            b"java/lang/Object",
            header(&loader, object.clone(), None, Vec::new()),
        );
        let bound = method_member(
            &loader,
            CALLER,
            &caller,
            b"tag",
            b"(Ljava/lang/Object;)Ljava/lang/Object;",
            application,
            vec![object_node],
        );
        assert!(matches!(
            declared_call_binding(
                &mut types,
                &bound,
                Some(&[string_node]),
                &mut selected,
                &mut budget
            ),
            Ok(DependencyResult::Found(true))
        ));
    }
}

#[cfg(test)]
mod standalone_declared_closure_tests {
    use super::*;
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
        SnapshotId,
    };

    const CHILD: &[u8] = b"flow/Child";

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 16,
            analysis_steps: 1 << 16,
            dependency_depth: 32,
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

    fn class(
        types: &mut DeclaredGenericTypes,
        budget: &mut Budget,
        loader: &LoaderId,
        owner: &[u8],
        definition: &PhysicalDefinitionId,
        arguments: Vec<usize>,
    ) -> usize {
        intern(
            types,
            Ty::Reference {
                declaration: ResolvedMemberRef {
                    loader: loader.clone(),
                    definition: definition.clone(),
                    member: SymbolRef::Class {
                        owner: JvmBytes(owner.to_vec()),
                    },
                },
                arguments,
            },
            budget,
        )
        .expect("the application node interns")
    }

    /// The shape of `flow/Child.knownFlow`: a non-generic class above a parameterized parent,
    /// `this` typed `Child`, the `Base<List<Foo>>` ancestor its class head substitutes, and the
    /// external `List<Foo>` application the body reads through.
    struct Arena {
        types: DeclaredGenericTypes,
        loader: LoaderId,
        list: PhysicalDefinitionId,
        base: PhysicalDefinitionId,
        child: PhysicalDefinitionId,
        list_foo: usize,
        base_list_foo: usize,
    }

    impl Arena {
        fn new(owner: &[u8], method: &[u8]) -> Self {
            let loader = LoaderId("test-loader".to_owned());
            let (child, mid, base, list, foo) = (
                definition("child"),
                definition("mid"),
                definition("base"),
                definition("list"),
                definition("foo"),
            );
            let mut types = DeclaredGenericTypes {
                declaration: Some(ResolvedMemberRef {
                    loader: loader.clone(),
                    definition: child.clone(),
                    member: SymbolRef::Method {
                        owner: JvmBytes(owner.to_vec()),
                        name: JvmBytes(method.to_vec()),
                        descriptor: JvmBytes(b"()V".to_vec()),
                    },
                }),
                ..DeclaredGenericTypes::default()
            };
            let mut budget = Budget::new(limits());
            let foo_node = class(
                &mut types,
                &mut budget,
                &loader,
                b"identity/Foo",
                &foo,
                Vec::new(),
            );
            let list_foo = class(
                &mut types,
                &mut budget,
                &loader,
                b"java/util/List",
                &list,
                vec![foo_node],
            );
            let base_list_foo = class(
                &mut types,
                &mut budget,
                &loader,
                b"flow/Base",
                &base,
                vec![list_foo],
            );
            let mid_foo = class(
                &mut types,
                &mut budget,
                &loader,
                b"flow/Mid",
                &mid,
                vec![foo_node],
            );
            let receiver = class(&mut types, &mut budget, &loader, owner, &child, Vec::new());
            types.receiver = Some(receiver);
            types.relations = vec![
                (receiver, mid_foo),
                (mid_foo, base_list_foo),
                (receiver, base_list_foo),
            ];
            Self {
                types,
                loader,
                list,
                base,
                child,
                list_foo,
                base_list_foo,
            }
        }

        fn call(
            &self,
            owner: &[u8],
            name: &[u8],
            definition: &PhysicalDefinitionId,
            application: usize,
        ) -> DeclaredGenericMemberTypes {
            DeclaredGenericMemberTypes::Method {
                bci: 4,
                declaration: ResolvedMemberRef {
                    loader: self.loader.clone(),
                    definition: definition.clone(),
                    member: SymbolRef::Method {
                        owner: JvmBytes(owner.to_vec()),
                        name: JvmBytes(name.to_vec()),
                        descriptor: JvmBytes(b"(I)Ljava/lang/Object;".to_vec()),
                    },
                },
                application,
                parameters: Vec::new(),
                erased_parameters: Vec::new(),
                result: None,
                erased_result: None,
                throws: Vec::new(),
            }
        }

        fn permits(&self, members: &[DeclaredGenericMemberTypes]) -> bool {
            standalone_declared_closure(&self.types, members.iter(), &mut Budget::new(limits()))
                .expect("the verdict is charged within the test budget")
        }
    }

    /// `knownFlow`, under renamed class and method spellings: the one bound member is `get` on
    /// the external `List<Foo>`, which needs no header this body cannot publish.
    #[test]
    fn admits_external_member_of_a_non_generic_declaration() {
        for (owner, method) in [(CHILD, &b"knownFlow"[..]), (b"other/Leaf", &b"renamed"[..])] {
            let arena = Arena::new(owner, method);
            assert!(arena.permits(&[]), "no bound member closes on its own");
            let get = arena.call(b"java/util/List", b"get", &arena.list, arena.list_foo);
            assert!(
                arena.permits(&[get]),
                "an external application needs no header"
            );
        }
    }

    /// `inheritedMethod`/`inheritedField`: `this` reaches the member through the parameterized
    /// `Base<List<Foo>>` only the class head substitutes. The same application is independent
    /// once no `this` reaches it, and a field is a class component wherever it is declared.
    #[test]
    fn refuses_member_reached_through_this_parameterized_ancestor() {
        let arena = Arena::new(CHILD, b"inheritedMethod");
        let inherited = arena.call(b"flow/Base", b"getBase", &arena.base, arena.base_list_foo);
        assert!(!arena.permits(std::slice::from_ref(&inherited)));

        let mut receiverless = Arena::new(CHILD, b"staticKnown");
        receiverless.types.receiver = None;
        assert!(receiverless.permits(std::slice::from_ref(&inherited)));

        let field = DeclaredGenericMemberTypes::Field {
            bci: 4,
            declaration: ResolvedMemberRef {
                loader: arena.loader.clone(),
                definition: arena.list.clone(),
                member: SymbolRef::Field {
                    owner: JvmBytes(b"java/util/List".to_vec()),
                    name: JvmBytes(b"size".to_vec()),
                    descriptor: JvmBytes(b"I".to_vec()),
                },
            },
            access_flags: 0x0001,
            application: arena.list_foo,
            ty: arena.list_foo,
            erased_ty: arena.list_foo,
        };
        assert!(!arena.permits(&[field]));
    }

    /// A same-class call, a refused class head, and any lexical type parameter are each refused
    /// on their own, with no other member bound.
    #[test]
    fn refuses_same_class_member_raw_fallback_and_type_parameters() {
        let arena = Arena::new(CHILD, b"knownFlow");
        let helper = arena.call(
            CHILD,
            b"helper",
            &arena.child,
            arena.types.receiver.expect("this is typed"),
        );
        assert!(!arena.permits(&[helper]));

        let mut fallback = Arena::new(CHILD, b"knownFlow");
        fallback.types.raw_header_fallback = true;
        assert!(!fallback.permits(&[]));

        let mut binders = Arena::new(CHILD, b"knownFlow");
        let mut budget = Budget::new(limits());
        let variable = intern(
            &mut binders.types,
            Ty::Variable {
                loader: binders.loader.clone(),
                owner: binders.child.clone(),
                method: None,
                ordinal: 0,
                name: JvmBytes(b"T".to_vec()),
                erasure: JvmBytes(b"Ljava/lang/Object;".to_vec()),
            },
            &mut budget,
        )
        .expect("the class binder interns");
        binders.types.class_parameters.push(variable);
        assert!(!binders.permits(&[]));
    }
}

#[cfg(test)]
mod walk_hierarchy_cycle_tests {
    use super::*;
    use crate::facts::ACC_PUBLIC;
    use crate::source_proof::GenericHeaderSignatures;
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
        SnapshotId,
    };
    use jarde_reader::signature::{
        ClassSignature, ClassSignatureErasureProof, ClassType, ClassTypeSegment, SignatureType,
        TypeArgument, TypeParameter, TypeParameterErasure,
    };
    use std::sync::Arc;

    fn class_type(name: &[u8], arguments: Vec<TypeArgument>) -> ClassType {
        ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: name.to_vec(),
                arguments,
            }],
        }
    }

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 16,
            ir_edges: 1 << 16,
            analysis_steps: 1 << 16,
            dependency_depth: 32,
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

    struct Selected {
        loader: LoaderId,
        headers: BTreeMap<Vec<u8>, ReferenceClassHeader>,
    }

    impl Selected {
        fn new() -> Self {
            Self {
                loader: LoaderId("cycle-loader".to_owned()),
                headers: BTreeMap::new(),
            }
        }

        /// A selected class without a class Signature: the walk reads its parents as raw edges.
        fn add(
            &mut self,
            owner: &[u8],
            super_name: Option<&[u8]>,
            interfaces: &[&[u8]],
        ) -> PhysicalDefinitionId {
            let definition = definition(std::str::from_utf8(owner).expect("test names are UTF-8"));
            self.headers.insert(
                owner.to_vec(),
                ReferenceClassHeader {
                    loader: self.loader.clone(),
                    definition: definition.clone(),
                    flags: ACC_PUBLIC,
                    super_name: super_name.map(Vec::from),
                    interfaces: interfaces.iter().map(|name| Vec::from(*name)).collect(),
                    fields: Vec::new(),
                    methods: Vec::new(),
                    generic_signatures: Some(Arc::new(GenericHeaderSignatures {
                        class: None,
                        fields: Vec::new(),
                        methods: Vec::new(),
                    })),
                },
            );
            definition
        }

        fn application(&self, types: &mut DeclaredGenericTypes, owner: &[u8]) -> usize {
            let header = &self.headers[owner];
            intern(
                types,
                Ty::Reference {
                    declaration: ResolvedMemberRef {
                        loader: header.loader.clone(),
                        definition: header.definition.clone(),
                        member: SymbolRef::Class {
                            owner: JvmBytes(owner.to_vec()),
                        },
                    },
                    arguments: Vec::new(),
                },
                &mut Budget::new(limits()),
            )
            .expect("the application interns")
        }

        fn target(&self, owner: &[u8]) -> ResolvedMemberRef {
            let header = &self.headers[owner];
            ResolvedMemberRef {
                loader: header.loader.clone(),
                definition: header.definition.clone(),
                member: SymbolRef::Class {
                    owner: JvmBytes(owner.to_vec()),
                },
            }
        }

        /// A selected class with a class Signature, used for generic and signature-carrying
        /// non-generic classes alike.
        fn add_generic(
            &mut self,
            owner: &[u8],
            super_name: Option<&[u8]>,
            signature: ClassSignature,
        ) -> PhysicalDefinitionId {
            let proof = ClassSignatureErasureProof {
                type_parameters: signature
                    .type_parameters
                    .iter()
                    .map(|parameter| TypeParameterErasure {
                        name: parameter.name.clone(),
                        descriptor: b"Ljava/lang/Object;".to_vec(),
                    })
                    .collect(),
                superclass: super_name.map(Vec::from).unwrap_or_default(),
                interfaces: Vec::new(),
            };
            let definition = definition(std::str::from_utf8(owner).expect("test names are UTF-8"));
            self.headers.insert(
                owner.to_vec(),
                ReferenceClassHeader {
                    loader: self.loader.clone(),
                    definition: definition.clone(),
                    flags: ACC_PUBLIC,
                    super_name: super_name.map(Vec::from),
                    interfaces: Vec::new(),
                    fields: Vec::new(),
                    methods: Vec::new(),
                    generic_signatures: Some(Arc::new(GenericHeaderSignatures {
                        class: Some((signature, proof)),
                        fields: Vec::new(),
                        methods: Vec::new(),
                    })),
                },
            );
            definition
        }

        /// The application node the walk reaches for `owner`, found by physical owner name.
        fn seen_node(&self, types: &DeclaredGenericTypes, seen: &[usize], owner: &[u8]) -> usize {
            seen.iter()
                .copied()
                .find(|node| {
                    matches!(
                        &types.types[*node],
                        Ty::Reference { declaration, .. }
                            if declaration.member == SymbolRef::Class {
                                owner: JvmBytes(owner.to_vec()),
                            }
                    )
                })
                .expect("the walk reached the owner")
        }
    }

    impl RecoveryHeaders for Selected {
        type Error = jarde_reader::error::Error;

        fn caller_loader(&self) -> &LoaderId {
            &self.loader
        }

        fn selected_from(
            &mut self,
            initiating_loader: &LoaderId,
            owner: &[u8],
            _budget: &mut Budget,
        ) -> std::result::Result<DependencyResult<ReferenceClassHeader>, Self::Error> {
            Ok(match self.headers.get(owner) {
                Some(header) if &header.loader == initiating_loader => {
                    DependencyResult::Found(header.clone())
                }
                _ => DependencyResult::Unknown,
            })
        }

        fn platform_unprovided(
            &mut self,
            _owner: &[u8],
            _budget: &mut Budget,
        ) -> std::result::Result<bool, Self::Error> {
            Ok(false)
        }
    }

    /// `Root extends A implements B; A extends B; B extends A implements C`. Each of A and B is
    /// first reached from Root, so neither repeat sits on the branch that reaches it again.
    fn cross_cycle() -> (DeclaredGenericTypes, Selected, [usize; 4]) {
        let mut headers = Selected::new();
        headers.add(b"cycle/A", Some(b"cycle/B"), &[]);
        headers.add(b"cycle/C", None, &[]);
        headers.add(b"cycle/B", Some(b"cycle/A"), &[b"cycle/C"]);
        headers.add(b"cycle/Root", Some(b"cycle/A"), &[b"cycle/B"]);
        let mut types = DeclaredGenericTypes::default();
        let nodes = [
            headers.application(&mut types, b"cycle/Root"),
            headers.application(&mut types, b"cycle/A"),
            headers.application(&mut types, b"cycle/B"),
            headers.application(&mut types, b"cycle/C"),
        ];
        (types, headers, nodes)
    }

    /// The suspect: a cycle among edges the walk actually traversed is not a closed hierarchy,
    /// and every caller of the walk must refuse it instead of proving a relation through it.
    #[test]
    fn cross_branch_parent_cycle_is_unknown_through_every_caller() {
        let (mut types, mut headers, [root, _a, _b, c]) = cross_cycle();
        let mut budget = Budget::new(limits());
        assert!(matches!(
            walk_hierarchy(&mut types, root, None, &mut headers, &mut budget).unwrap(),
            DependencyResult::Unknown
        ));
        assert!(matches!(
            declared_supertype(
                &mut types,
                root,
                &headers.target(b"cycle/C"),
                &mut headers,
                &mut budget
            )
            .unwrap(),
            DependencyResult::Unknown
        ));
        assert!(matches!(
            declared_assignable(&mut types, root, c, &mut headers, &mut budget).unwrap(),
            DependencyResult::Unknown
        ));
        prove_declared_relations(&mut types, &mut headers, &mut budget).unwrap();
        assert!(
            !types.relations.iter().any(|(from, _)| *from == root),
            "a cyclic closure contributes no relation: {:?}",
            types.relations
        );
    }

    /// Demand semantics are unchanged: a target reached directly is proved by the edge that
    /// reached it without forcing its own parents, so the cycle behind it does not refuse it.
    #[test]
    fn a_directly_reached_target_is_proved_without_crossing_the_cycle() {
        let (mut types, mut headers, [root, a, b, _c]) = cross_cycle();
        let mut budget = Budget::new(limits());
        for (owner, node) in [(b"cycle/A", a), (b"cycle/B", b)] {
            assert!(matches!(
                declared_supertype(
                    &mut types,
                    root,
                    &headers.target(owner),
                    &mut headers,
                    &mut budget
                )
                .unwrap(),
                DependencyResult::Found(found) if found == node
            ));
        }
        assert!(matches!(
            declared_assignable(&mut types, root, a, &mut headers, &mut budget).unwrap(),
            DependencyResult::Found(true)
        ));
    }

    /// The verdicts beside the cycle refusal: a diamond meeting at the same application stays
    /// Found, a parent naming a class already on its own branch stays Unknown, and a selected
    /// header the supplier lacks leaves the closure Unknown rather than Missing.
    #[test]
    fn diamond_branch_cycle_and_absent_header_keep_their_verdicts() {
        let mut headers = Selected::new();
        headers.add(b"cycle/D", None, &[]);
        headers.add(b"cycle/A", Some(b"cycle/D"), &[]);
        headers.add(b"cycle/B", Some(b"cycle/D"), &[]);
        headers.add(b"cycle/Root", Some(b"cycle/A"), &[b"cycle/B"]);
        let mut types = DeclaredGenericTypes::default();
        let root = headers.application(&mut types, b"cycle/Root");
        let d = headers.application(&mut types, b"cycle/D");
        let mut budget = Budget::new(limits());
        assert!(matches!(
            walk_hierarchy(&mut types, root, None, &mut headers, &mut budget).unwrap(),
            DependencyResult::Found(seen) if seen.len() == 4
        ));
        assert!(matches!(
            declared_assignable(&mut types, root, d, &mut headers, &mut budget).unwrap(),
            DependencyResult::Found(true)
        ));

        let mut headers = Selected::new();
        headers.add(b"cycle/Self", Some(b"cycle/Self"), &[]);
        headers.add(b"cycle/Root", Some(b"cycle/Self"), &[]);
        let self_node = headers.application(&mut types, b"cycle/Self");
        assert!(matches!(
            walk_hierarchy(&mut types, self_node, None, &mut headers, &mut budget).unwrap(),
            DependencyResult::Unknown
        ));

        let mut headers = Selected::new();
        headers.add(b"cycle/Root", Some(b"cycle/Absent"), &[]);
        let root = headers.application(&mut types, b"cycle/Root");
        assert!(matches!(
            walk_hierarchy(&mut types, root, None, &mut headers, &mut budget).unwrap(),
            DependencyResult::Unknown
        ));
    }

    /// `Child extends Mid` raw, `Mid<T> extends Fixed`, `Fixed extends Root<Str>`, `Root<T>`.
    /// The erasure Child inherits through the raw Mid must carry onto the outgoing edges of the
    /// non-generic Fixed, so the closure reaches a raw Root; starting at Fixed itself keeps the
    /// typed Root<Str> application with its Str argument.
    fn erasure_chain() -> (DeclaredGenericTypes, Selected, usize, usize) {
        let mut headers = Selected::new();
        headers.add(b"e/Child", Some(b"e/Mid"), &[]);
        headers.add_generic(
            b"e/Mid",
            Some(b"e/Fixed"),
            ClassSignature {
                type_parameters: vec![TypeParameter {
                    name: b"T".to_vec(),
                    class_bound: None,
                    interface_bounds: Vec::new(),
                }],
                superclass: class_type(b"e/Fixed", Vec::new()),
                interfaces: Vec::new(),
            },
        );
        headers.add_generic(
            b"e/Fixed",
            Some(b"e/Root"),
            ClassSignature {
                type_parameters: Vec::new(),
                superclass: class_type(
                    b"e/Root",
                    vec![TypeArgument::Exact(SignatureType::Class(class_type(
                        b"e/Str",
                        Vec::new(),
                    )))],
                ),
                interfaces: Vec::new(),
            },
        );
        headers.add_generic(
            b"e/Root",
            Some(b"e/Base"),
            ClassSignature {
                type_parameters: vec![TypeParameter {
                    name: b"T".to_vec(),
                    class_bound: None,
                    interface_bounds: Vec::new(),
                }],
                superclass: class_type(b"e/Base", Vec::new()),
                interfaces: Vec::new(),
            },
        );
        headers.add(b"e/Base", None, &[]);
        headers.add(b"e/Str", None, &[]);
        let mut types = DeclaredGenericTypes::default();
        let child = headers.application(&mut types, b"e/Child");
        let fixed = headers.application(&mut types, b"e/Fixed");
        (types, headers, child, fixed)
    }

    /// Red to green: the inherited erasure survives the non-generic Fixed, so Child's closure
    /// contains only the raw Root application and never a typed Root<Str>.
    #[test]
    fn inherited_erasure_reaches_raw_root_through_nongeneric_fixed() {
        let (mut types, mut headers, child, _fixed) = erasure_chain();
        let mut budget = Budget::new(limits());
        let seen = match walk_hierarchy(&mut types, child, None, &mut headers, &mut budget).unwrap()
        {
            DependencyResult::Found(seen) => seen,
            _ => panic!("the erased closure must complete"),
        };
        let root = headers.seen_node(&types, &seen, b"e/Root");
        let Ty::Reference { arguments, .. } = &types.types[root] else {
            unreachable!()
        };
        assert!(
            arguments.is_empty(),
            "the inherited erasure must reach Root raw, got {arguments:?}"
        );
    }

    /// The independent start at Fixed is typed: its Root application carries the Str argument,
    /// proving the erasure mode stays per walk and never erases Fixed's own declared types.
    #[test]
    fn typed_start_at_fixed_retains_the_root_argument() {
        let (mut types, mut headers, _child, fixed) = erasure_chain();
        let mut budget = Budget::new(limits());
        let seen = match walk_hierarchy(&mut types, fixed, None, &mut headers, &mut budget).unwrap()
        {
            DependencyResult::Found(seen) => seen,
            _ => panic!("the typed closure must complete"),
        };
        let root = headers.seen_node(&types, &seen, b"e/Root");
        let Ty::Reference { arguments, .. } = &types.types[root] else {
            unreachable!()
        };
        let [argument] = arguments.as_slice() else {
            panic!("Root must be applied to one argument, got {arguments:?}")
        };
        let Ty::Reference { declaration, .. } = &types.types[*argument] else {
            panic!("the Root argument must be the Str reference")
        };
        assert_eq!(
            declaration.member,
            SymbolRef::Class {
                owner: JvmBytes(b"e/Str".to_vec())
            }
        );
    }
}

#[cfg(test)]
mod strict_invocation_widening_tests {
    use super::*;
    use crate::facts::ACC_PUBLIC;
    use crate::source_proof::GenericHeaderSignatures;
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
        SnapshotId,
    };
    use std::sync::Arc;

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 16,
            ir_edges: 1 << 16,
            analysis_steps: 1 << 16,
            dependency_depth: 32,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        }
    }

    struct Selected {
        loader: LoaderId,
        headers: BTreeMap<Vec<u8>, ReferenceClassHeader>,
    }

    impl Selected {
        fn new() -> Self {
            Self {
                loader: LoaderId("widen-loader".to_owned()),
                headers: BTreeMap::new(),
            }
        }

        fn add(&mut self, owner: &[u8], super_name: Option<&[u8]>) {
            let name = std::str::from_utf8(owner).expect("test names are UTF-8");
            self.headers.insert(
                owner.to_vec(),
                ReferenceClassHeader {
                    loader: self.loader.clone(),
                    definition: PhysicalDefinitionId {
                        location: PhysicalClassLocation::StandaloneRoot {
                            snapshot: SnapshotId(name.to_owned()),
                        },
                        class_bytes: ClassBytesId {
                            digest: Digest(name.to_owned()),
                            length: 1,
                        },
                        variant: PhysicalVariant::Base,
                    },
                    flags: ACC_PUBLIC,
                    super_name: super_name.map(Vec::from),
                    interfaces: Vec::new(),
                    fields: Vec::new(),
                    methods: Vec::new(),
                    generic_signatures: Some(Arc::new(GenericHeaderSignatures {
                        class: None,
                        fields: Vec::new(),
                        methods: Vec::new(),
                    })),
                },
            );
        }

        fn reference(&self, types: &mut DeclaredGenericTypes, owner: &[u8]) -> usize {
            let header = &self.headers[owner];
            intern(
                types,
                Ty::Reference {
                    declaration: ResolvedMemberRef {
                        loader: header.loader.clone(),
                        definition: header.definition.clone(),
                        member: SymbolRef::Class {
                            owner: JvmBytes(owner.to_vec()),
                        },
                    },
                    arguments: Vec::new(),
                },
                &mut Budget::new(limits()),
            )
            .expect("the reference interns")
        }
    }

    impl RecoveryHeaders for Selected {
        type Error = jarde_reader::error::Error;

        fn caller_loader(&self) -> &LoaderId {
            &self.loader
        }

        fn selected_from(
            &mut self,
            initiating_loader: &LoaderId,
            owner: &[u8],
            _budget: &mut Budget,
        ) -> std::result::Result<DependencyResult<ReferenceClassHeader>, Self::Error> {
            Ok(match self.headers.get(owner) {
                Some(header) if &header.loader == initiating_loader => {
                    DependencyResult::Found(header.clone())
                }
                _ => DependencyResult::Unknown,
            })
        }

        fn platform_unprovided(
            &mut self,
            _owner: &[u8],
            _budget: &mut Budget,
        ) -> std::result::Result<bool, Self::Error> {
            Ok(false)
        }
    }

    fn base(types: &mut DeclaredGenericTypes, descriptor: u8) -> usize {
        intern(types, Ty::Base(descriptor), &mut Budget::new(limits())).expect("base interns")
    }

    fn array(types: &mut DeclaredGenericTypes, component: usize) -> usize {
        intern(types, Ty::Array(component), &mut Budget::new(limits())).expect("array interns")
    }

    fn widens(
        types: &mut DeclaredGenericTypes,
        headers: &mut Selected,
        from: usize,
        to: usize,
    ) -> bool {
        matches!(
            conversion(types, headers, from, to),
            DependencyResult::Found(true)
        )
    }

    fn conversion(
        types: &mut DeclaredGenericTypes,
        headers: &mut Selected,
        from: usize,
        to: usize,
    ) -> DependencyResult<bool> {
        strict_reference_widening(
            types,
            from,
            to,
            headers,
            &mut Budget::new(limits()),
            0,
            RawApplication::Strict,
        )
        .expect("the conversion is budgeted")
    }

    #[test]
    fn primitive_widening_follows_jls_and_stops_at_identity() {
        let mut types = DeclaredGenericTypes::default();
        let mut headers = Selected::new();
        let byte = base(&mut types, b'B');
        let short = base(&mut types, b'S');
        let char = base(&mut types, b'C');
        let int = base(&mut types, b'I');
        let long = base(&mut types, b'J');
        let float = base(&mut types, b'F');
        let double = base(&mut types, b'D');
        let boolean = base(&mut types, b'Z');
        for (from, to) in [
            (byte, short),
            (byte, int),
            (byte, long),
            (byte, float),
            (byte, double),
            (short, int),
            (short, long),
            (short, float),
            (short, double),
            (char, int),
            (char, long),
            (char, float),
            (char, double),
            (int, long),
            (int, float),
            (int, double),
            (long, float),
            (long, double),
            (float, double),
        ] {
            assert!(widens(&mut types, &mut headers, from, to));
            assert!(widens(&mut types, &mut headers, from, from));
            assert!(!widens(&mut types, &mut headers, to, from));
        }
        assert!(!widens(&mut types, &mut headers, char, short));
        assert!(!widens(&mut types, &mut headers, short, char));
        assert!(!widens(&mut types, &mut headers, boolean, int));
        assert!(!widens(&mut types, &mut headers, int, boolean));
    }

    #[test]
    fn primitive_array_components_do_not_promote() {
        let mut types = DeclaredGenericTypes::default();
        let mut headers = Selected::new();
        let byte = base(&mut types, b'B');
        let int = base(&mut types, b'I');
        let bytes = array(&mut types, byte);
        let ints = array(&mut types, int);
        let bytes_2 = array(&mut types, bytes);
        let ints_2 = array(&mut types, ints);
        assert!(widens(&mut types, &mut headers, bytes, bytes));
        assert!(!widens(&mut types, &mut headers, bytes, ints));
        assert!(!widens(&mut types, &mut headers, ints, bytes));
        assert!(!widens(&mut types, &mut headers, bytes_2, ints_2));
    }

    /// `tag(Object, short)` and `tag(String, int)` are both phase-1 applicable to
    /// `(Object, short)`, and neither formal set is strictly more specific.
    #[test]
    fn object_short_versus_string_int_is_not_strictly_more_specific() {
        let mut headers = Selected::new();
        headers.add(b"java/lang/Object", None);
        headers.add(b"java/lang/String", Some(b"java/lang/Object"));
        let mut types = DeclaredGenericTypes::default();
        let object = headers.reference(&mut types, b"java/lang/Object");
        let string = headers.reference(&mut types, b"java/lang/String");
        let short = base(&mut types, b'S');
        let int = base(&mut types, b'I');
        let strings = array(&mut types, string);
        let objects = array(&mut types, object);
        assert!(widens(&mut types, &mut headers, string, object));
        assert!(!widens(&mut types, &mut headers, object, string));
        assert!(widens(&mut types, &mut headers, strings, objects));
        assert!(!widens(&mut types, &mut headers, objects, strings));
        assert!(widens(&mut types, &mut headers, short, int));
        let mut budget = Budget::new(limits());
        let original = formal_set_strictly_more_specific(
            &mut types,
            &[object, short],
            &[string, int],
            &mut headers,
            &mut budget,
        )
        .expect("specificity is budgeted");
        let competitor = formal_set_strictly_more_specific(
            &mut types,
            &[string, int],
            &[object, short],
            &mut headers,
            &mut budget,
        )
        .expect("specificity is budgeted");
        assert!(matches!(original, DependencyResult::Found(false)));
        assert!(matches!(competitor, DependencyResult::Found(false)));
        assert!(matches!(
            formal_set_strictly_more_specific(
                &mut types,
                &[short],
                &[int],
                &mut headers,
                &mut budget,
            )
            .expect("specificity is budgeted"),
            DependencyResult::Found(true)
        ));
    }

    /// An array converts to no proved reference: the JVM intrinsic array supertypes stay
    /// unresolved (no header proves them here), while an unrelated class is refuted.
    #[test]
    fn array_to_reference_stays_unresolved_for_intrinsic_supertypes() {
        let mut headers = Selected::new();
        headers.add(b"java/lang/Object", None);
        headers.add(b"java/lang/Cloneable", None);
        headers.add(b"java/io/Serializable", None);
        headers.add(b"java/lang/String", Some(b"java/lang/Object"));
        let mut types = DeclaredGenericTypes::default();
        let object = headers.reference(&mut types, b"java/lang/Object");
        let cloneable = headers.reference(&mut types, b"java/lang/Cloneable");
        let serializable = headers.reference(&mut types, b"java/io/Serializable");
        let string = headers.reference(&mut types, b"java/lang/String");
        let strings = array(&mut types, string);
        assert!(matches!(
            conversion(&mut types, &mut headers, strings, object),
            DependencyResult::Unknown
        ));
        assert!(matches!(
            conversion(&mut types, &mut headers, strings, cloneable),
            DependencyResult::Unknown
        ));
        assert!(matches!(
            conversion(&mut types, &mut headers, strings, serializable),
            DependencyResult::Unknown
        ));
        assert!(matches!(
            conversion(&mut types, &mut headers, strings, string),
            DependencyResult::Found(false)
        ));
    }
}

#[cfg(test)]
mod method_source_arguments_step_tests {
    use super::*;
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
        SnapshotId,
    };

    fn variable(types: &mut DeclaredGenericTypes, ordinal: usize) -> usize {
        intern(
            types,
            Ty::Variable {
                loader: LoaderId("step-loader".to_owned()),
                owner: PhysicalDefinitionId {
                    location: PhysicalClassLocation::StandaloneRoot {
                        snapshot: SnapshotId("step".to_owned()),
                    },
                    class_bytes: ClassBytesId {
                        digest: Digest("step".to_owned()),
                        length: 1,
                    },
                    variant: PhysicalVariant::Base,
                },
                method: None,
                ordinal,
                name: JvmBytes(format!("T{ordinal}").into_bytes()),
                erasure: JvmBytes(b"Ljava/lang/Object;".to_vec()),
            },
            &mut steps_budget(u64::MAX),
        )
        .expect("a variable node interns")
    }

    fn base(types: &mut DeclaredGenericTypes, descriptor: u8) -> usize {
        intern(types, Ty::Base(descriptor), &mut steps_budget(u64::MAX))
            .expect("a base node interns")
    }

    /// A budget whose only tight dimension is analysis steps: every node read is one step.
    fn steps_budget(analysis_steps: u64) -> Budget {
        Budget::new(Limits {
            ir_items: 1 << 16,
            analysis_steps,
            dependency_depth: 32,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    /// An application that already answers yes does not end the walk: the next node is still
    /// polled and charged, and that one step is what a one-step budget refuses and a two-step
    /// budget admits.
    #[test]
    fn a_true_first_node_still_pays_for_the_next_node() {
        let mut types = DeclaredGenericTypes::default();
        let application = variable(&mut types, 0);
        let parameter = base(&mut types, b'I');

        let mut two_steps = steps_budget(2);
        assert!(
            method_has_source_arguments(
                &types,
                application,
                std::slice::from_ref(&parameter),
                None,
                &mut two_steps
            )
            .expect("two nodes fit two analysis steps")
        );
        assert_eq!(two_steps.usage().analysis_steps, 2);

        let mut one_step = steps_budget(1);
        assert!(
            matches!(
                method_has_source_arguments(
                    &types,
                    application,
                    std::slice::from_ref(&parameter),
                    None,
                    &mut one_step
                ),
                Err(jarde_reader::error::Error::BudgetExceeded { .. })
            ),
            "the second node's own step must be the one the budget refuses"
        );
        assert_eq!(one_step.usage().analysis_steps, 1);
    }
}

#[cfg(test)]
mod declared_throws_type_variable_tests {
    use super::*;
    use crate::facts::{ACC_PUBLIC, ACC_STATIC};
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
        SnapshotId,
    };

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 18,
            ir_edges: 1 << 18,
            analysis_steps: 1 << 18,
            dependency_depth: 32,
            nested_depth: 32,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        }
    }

    fn def(tag: &str) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId(tag.to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest(tag.to_owned()),
                length: 1,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn class_ref(loader: &LoaderId, owner: &[u8], tag: &str) -> ResolvedMemberRef {
        ResolvedMemberRef {
            loader: loader.clone(),
            definition: def(tag),
            member: SymbolRef::Class {
                owner: JvmBytes(owner.to_vec()),
            },
        }
    }

    fn add_class_node(
        types: &mut DeclaredGenericTypes,
        loader: &LoaderId,
        owner: &[u8],
        tag: &str,
        budget: &mut Budget,
    ) -> usize {
        let decl = class_ref(loader, owner, tag);
        types
            .spellings
            .push((JvmBytes(owner.to_vec()), decl.clone()));
        let node = intern(
            types,
            Ty::Reference {
                declaration: decl,
                arguments: Vec::new(),
            },
            budget,
        )
        .unwrap();
        types.admissible.push(node);
        node
    }

    #[test]
    fn declared_method_declaration_supports_throwable_and_subclass_type_variables_and_omitted_caret()
     {
        let mut budget = Budget::new(limits());
        let loader = LoaderId("app".to_owned());
        let owner_def = def("demo/Runner");

        // 1. `<T, E extends Throwable> T run(T x) throws E`
        {
            let mut types = DeclaredGenericTypes::default();
            let obj = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Object",
                "Object",
                &mut budget,
            );
            let thr = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Throwable",
                "Throwable",
                &mut budget,
            );
            let desc = b"(Ljava/lang/Object;)Ljava/lang/Object;";
            let sig = jarde_reader::signature::parse_method_signature(
                b"<T:Ljava/lang/Object;E:Ljava/lang/Throwable;>(TT;)TT;^TE;",
                &mut budget,
            )
            .unwrap();
            types.declaration = Some(ResolvedMemberRef {
                loader: loader.clone(),
                definition: owner_def.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"demo/Runner".to_vec()),
                    name: JvmBytes(b"run".to_vec()),
                    descriptor: JvmBytes(desc.to_vec()),
                },
            });
            types.method_signature = Some(sig);
            let t_node = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: Some((JvmBytes(b"run".to_vec()), JvmBytes(desc.to_vec()))),
                    ordinal: 0,
                    name: JvmBytes(b"T".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Object;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            let e_node = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: Some((JvmBytes(b"run".to_vec()), JvmBytes(desc.to_vec()))),
                    ordinal: 1,
                    name: JvmBytes(b"E".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Throwable;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            types.method_parameters = vec![t_node, e_node];
            types.bounds.push((t_node, vec![obj]));
            types.bounds.push((e_node, vec![thr]));
            types.admissible.extend([t_node, e_node]);
            types.parameters = vec![(0, t_node)];
            types.result = Some(t_node);

            let decl = declared_method_declaration(
                &types,
                &[(0, "x".to_owned())],
                b"run",
                ACC_PUBLIC | ACC_STATIC,
                &["java.lang.Throwable".to_owned()],
                &mut budget,
            )
            .unwrap();
            assert_eq!(
                decl.as_deref(),
                Some(
                    "public static <T extends java.lang.Object, E extends java.lang.Throwable> T run(T x) throws E"
                )
            );

            // Inadmissible E must refuse.
            let mut inadmissible = types.clone();
            inadmissible.admissible.retain(|n| *n != e_node);
            assert!(
                declared_method_declaration(
                    &inadmissible,
                    &[(0, "x".to_owned())],
                    b"run",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.lang.Throwable".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none()
            );
        }

        // 2. `<E extends IOException> void f() throws E` (Throwable proved via relations)
        {
            let mut types = DeclaredGenericTypes::default();
            let thr = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Throwable",
                "Throwable",
                &mut budget,
            );
            let ioe = add_class_node(
                &mut types,
                &loader,
                b"java/io/IOException",
                "IOException",
                &mut budget,
            );
            types.relations.push((ioe, thr));
            let desc = b"()V";
            let sig = jarde_reader::signature::parse_method_signature(
                b"<E:Ljava/io/IOException;>()V^TE;",
                &mut budget,
            )
            .unwrap();
            types.declaration = Some(ResolvedMemberRef {
                loader: loader.clone(),
                definition: owner_def.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"demo/Runner".to_vec()),
                    name: JvmBytes(b"f".to_vec()),
                    descriptor: JvmBytes(desc.to_vec()),
                },
            });
            types.method_signature = Some(sig);
            let e_node = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: Some((JvmBytes(b"f".to_vec()), JvmBytes(desc.to_vec()))),
                    ordinal: 0,
                    name: JvmBytes(b"E".to_vec()),
                    erasure: JvmBytes(b"Ljava/io/IOException;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            types.method_parameters = vec![e_node];
            types.bounds.push((e_node, vec![ioe]));
            types.admissible.push(e_node);

            let decl = declared_method_declaration(
                &types,
                &[],
                b"f",
                ACC_PUBLIC | ACC_STATIC,
                &["java.io.IOException".to_owned()],
                &mut budget,
            )
            .unwrap();
            assert_eq!(
                decl.as_deref(),
                Some("public static <E extends java.io.IOException> void f() throws E")
            );

            // Physical throws mismatch must refuse.
            assert!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"f",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.lang.Exception".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none()
            );

            // Without proved Throwable supertype relation, must refuse!
            let mut unproved_rel = types.clone();
            unproved_rel.relations.clear();
            assert!(
                declared_method_declaration(
                    &unproved_rel,
                    &[],
                    b"f",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.io.IOException".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none()
            );
        }

        // 3. Concrete `<T> T f(T x) throws IOException` with omitted `^` in Signature
        {
            let mut types = DeclaredGenericTypes::default();
            let obj = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Object",
                "Object",
                &mut budget,
            );
            let desc = b"(Ljava/lang/Object;)Ljava/lang/Object;";
            let sig = jarde_reader::signature::parse_method_signature(
                b"<T:Ljava/lang/Object;>(TT;)TT;",
                &mut budget,
            )
            .unwrap();
            types.declaration = Some(ResolvedMemberRef {
                loader: loader.clone(),
                definition: owner_def.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"demo/Runner".to_vec()),
                    name: JvmBytes(b"f".to_vec()),
                    descriptor: JvmBytes(desc.to_vec()),
                },
            });
            types.method_signature = Some(sig);
            let t_node = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: Some((JvmBytes(b"f".to_vec()), JvmBytes(desc.to_vec()))),
                    ordinal: 0,
                    name: JvmBytes(b"T".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Object;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            types.method_parameters = vec![t_node];
            types.bounds.push((t_node, vec![obj]));
            types.admissible.push(t_node);
            types.parameters = vec![(0, t_node)];
            types.result = Some(t_node);

            let decl = declared_method_declaration(
                &types,
                &[(0, "x".to_owned())],
                b"f",
                ACC_PUBLIC | ACC_STATIC,
                &["java.io.IOException".to_owned()],
                &mut budget,
            )
            .unwrap();
            assert_eq!(
                decl.as_deref(),
                Some(
                    "public static <T extends java.lang.Object> T f(T x) throws java.io.IOException"
                )
            );
        }
    }

    #[test]
    fn declared_method_declaration_refuses_forged_non_throwable_and_static_class_type_variable_throws()
     {
        let mut budget = Budget::new(limits());
        let loader = LoaderId("app".to_owned());
        let owner_def = def("demo/Forged");

        // Counterexample 1: Forged `<T extends Object> void f() throws T` with `Exceptions: [java/lang/Object]`.
        {
            let mut types = DeclaredGenericTypes::default();
            let obj = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Object",
                "Object",
                &mut budget,
            );
            let desc = b"()V";
            let sig = jarde_reader::signature::parse_method_signature(
                b"<T:Ljava/lang/Object;>()V^TT;",
                &mut budget,
            )
            .unwrap();
            types.declaration = Some(ResolvedMemberRef {
                loader: loader.clone(),
                definition: owner_def.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"demo/Forged".to_vec()),
                    name: JvmBytes(b"f".to_vec()),
                    descriptor: JvmBytes(desc.to_vec()),
                },
            });
            types.method_signature = Some(sig);
            let t_node = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: Some((JvmBytes(b"f".to_vec()), JvmBytes(desc.to_vec()))),
                    ordinal: 0,
                    name: JvmBytes(b"T".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Object;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            types.method_parameters = vec![t_node];
            types.bounds.push((t_node, vec![obj]));
            types.admissible.push(t_node);

            assert!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"f",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.lang.Object".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none(),
                "forged non-Throwable type variable in throws must be refused"
            );
        }

        // Counterexample 2: `static` method referencing class-level `<E extends Throwable>` in throws.
        {
            let mut types = DeclaredGenericTypes::default();
            let thr = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Throwable",
                "Throwable",
                &mut budget,
            );
            let desc = b"()V";
            let sig =
                jarde_reader::signature::parse_method_signature(b"()V^TE;", &mut budget).unwrap();
            types.declaration = Some(ResolvedMemberRef {
                loader: loader.clone(),
                definition: owner_def.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"demo/Forged".to_vec()),
                    name: JvmBytes(b"g".to_vec()),
                    descriptor: JvmBytes(desc.to_vec()),
                },
            });
            types.method_signature = Some(sig);
            let class_e = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: None,
                    ordinal: 0,
                    name: JvmBytes(b"E".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Throwable;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            types.class_parameters = vec![class_e];
            types.bounds.push((class_e, vec![thr]));
            types.admissible.push(class_e);

            // Static method MUST refuse referencing class-level E!
            assert!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"g",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.lang.Throwable".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none(),
                "static method referencing class-level <E extends Throwable> must be refused"
            );

            // Instance method CAN reference class-level E!
            assert_eq!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"g",
                    ACC_PUBLIC,
                    &["java.lang.Throwable".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .as_deref(),
                Some("public void g() throws E")
            );
        }

        // 3. Forged static method referencing class-level `<E extends Throwable>` indirectly via
        //    bound chain: `static <X extends E> void bad() throws X` MUST be refused!
        {
            let mut types = DeclaredGenericTypes::default();
            let recv = add_class_node(&mut types, &loader, b"demo/Runner", "Runner", &mut budget);
            let thr = add_class_node(
                &mut types,
                &loader,
                b"java/lang/Throwable",
                "Throwable",
                &mut budget,
            );
            let desc = b"()V";
            let sig =
                jarde_reader::signature::parse_method_signature(b"<X:TE;>()V^TX;", &mut budget)
                    .unwrap();
            let method_ref = ResolvedMemberRef {
                loader: loader.clone(),
                definition: owner_def.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(b"demo/Runner".to_vec()),
                    name: JvmBytes(b"bad".to_vec()),
                    descriptor: JvmBytes(desc.to_vec()),
                },
            };
            types.declaration = Some(method_ref);
            types.method_signature = Some(sig);
            let class_e = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: None,
                    ordinal: 0,
                    name: JvmBytes(b"E".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Throwable;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            let method_x = intern(
                &mut types,
                Ty::Variable {
                    loader: loader.clone(),
                    owner: owner_def.clone(),
                    method: Some((JvmBytes(b"bad".to_vec()), JvmBytes(desc.to_vec()))),
                    ordinal: 0,
                    name: JvmBytes(b"X".to_vec()),
                    erasure: JvmBytes(b"Ljava/lang/Throwable;".to_vec()),
                },
                &mut budget,
            )
            .unwrap();
            types.class_parameters = vec![class_e];
            types.method_parameters = vec![method_x];
            types.bounds.push((class_e, vec![thr]));
            types.bounds.push((method_x, vec![class_e]));
            types.admissible.push(class_e);
            types.admissible.push(method_x);

            // Normal static method (`receiver = None`) MUST refuse.
            assert!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"bad",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.lang.Throwable".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none(),
                "static <X extends E> void bad() throws X referencing class E via bound chain must be refused"
            );

            // Even if `receiver` is populated (bypassing `spell_declared_type`'s receiver gate),
            // `is_throwable_node` MUST STILL reject class-level `E` on `ACC_STATIC` methods!
            types.receiver = Some(recv);
            assert!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"bad",
                    ACC_PUBLIC | ACC_STATIC,
                    &["java.lang.Throwable".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .is_none(),
                "static <X extends E> void bad() throws X must be refused by is_throwable_node even with receiver set"
            );

            // Control: non-static `<X extends E> void bad() throws X` is in scope and valid!
            assert_eq!(
                declared_method_declaration(
                    &types,
                    &[],
                    b"bad",
                    ACC_PUBLIC,
                    &["java.lang.Throwable".to_owned()],
                    &mut budget,
                )
                .unwrap()
                .as_deref(),
                Some("public <X extends E> void bad() throws X")
            );
        }
    }

    #[test]
    fn declared_method_declaration_spells_constructors_and_refuses_invalid_shapes() {
        let mut budget = Budget::new(limits());
        let loader = LoaderId("app".to_owned());
        let owner_def = def("flow/Anchor");

        let mut types = DeclaredGenericTypes::default();
        let string = add_class_node(
            &mut types,
            &loader,
            b"java/lang/String",
            "String",
            &mut budget,
        );
        let list_decl = class_ref(&loader, b"java/util/List", "List");
        types
            .spellings
            .push((JvmBytes(b"java/util/List".to_vec()), list_decl.clone()));
        let list_of_string = intern(
            &mut types,
            Ty::Reference {
                declaration: list_decl,
                arguments: vec![string],
            },
            &mut budget,
        )
        .unwrap();
        types.admissible.push(list_of_string);

        let desc = b"(Ljava/lang/String;Ljava/util/List;)V";
        let sig = jarde_reader::signature::parse_method_signature(
            b"(Ljava/lang/String;Ljava/util/List<Ljava/lang/String;>;)V",
            &mut budget,
        )
        .unwrap();
        types.declaration = Some(ResolvedMemberRef {
            loader: loader.clone(),
            definition: owner_def.clone(),
            member: SymbolRef::Method {
                owner: JvmBytes(b"flow/Anchor".to_vec()),
                name: JvmBytes(b"<init>".to_vec()),
                descriptor: JvmBytes(desc.to_vec()),
            },
        });
        types.method_signature = Some(sig);
        types.parameters = vec![(1, string), (2, list_of_string)];
        let formals = [(1, "arg1".to_owned()), (2, "arg2".to_owned())];

        assert_eq!(
            declared_method_declaration(&types, &formals, b"<init>", ACC_PUBLIC, &[], &mut budget)
                .unwrap()
                .as_deref(),
            Some("public Anchor(java.lang.String arg1, java.util.List<java.lang.String> arg2)")
        );
        assert_eq!(
            declared_method_declaration(&types, &formals, b"<init>", 0, &[], &mut budget)
                .unwrap()
                .as_deref(),
            Some("Anchor(java.lang.String arg1, java.util.List<java.lang.String> arg2)")
        );
        // Rejects non-constructor flags (static, varargs, multi-visibility).
        for bad_flags in [
            ACC_PUBLIC | ACC_STATIC,
            ACC_PUBLIC | 0x0080,
            0x0001 | 0x0002,
        ] {
            assert!(
                declared_method_declaration(
                    &types,
                    &formals,
                    b"<init>",
                    bad_flags,
                    &[],
                    &mut budget,
                )
                .unwrap()
                .is_none(),
                "invalid constructor flags {bad_flags:#x} must be refused"
            );
        }
        // Rejects nested class owners carrying `$`.
        let mut nested = types.clone();
        nested.declaration = Some(ResolvedMemberRef {
            loader,
            definition: owner_def,
            member: SymbolRef::Method {
                owner: JvmBytes(b"flow/Outer$Anchor".to_vec()),
                name: JvmBytes(b"<init>".to_vec()),
                descriptor: JvmBytes(desc.to_vec()),
            },
        });
        assert!(
            declared_method_declaration(&nested, &formals, b"<init>", ACC_PUBLIC, &[], &mut budget)
                .unwrap()
                .is_none(),
            "nested constructor owner with `$` must be refused"
        );
    }
}

#[cfg(test)]
mod declared_constructor_binding_tests {
    use super::*;
    use crate::facts::{ACC_PRIVATE, ACC_PUBLIC};
    use crate::source_proof::GenericHeaderSignatures;
    use jarde_reader::budget::Limits;
    use jarde_reader::classfile::{AttributeShell, MemberHeader};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmString, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };
    use std::sync::Arc;

    const ACC_PROTECTED: u16 = 0x0004;
    const ACC_VARARGS: u16 = 0x0080;

    fn limits() -> Limits {
        Limits {
            ir_items: 1 << 18,
            ir_edges: 1 << 18,
            analysis_steps: 1 << 18,
            dependency_depth: 32,
            nested_depth: 32,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        }
    }

    fn def(name: &str) -> PhysicalDefinitionId {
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

    fn ctor(descriptor: &str, access_flags: u16) -> MemberHeader {
        MemberHeader {
            name: JvmString::from_unicode("<init>"),
            descriptor: JvmString::from_unicode(descriptor),
            access_flags,
            attributes: Vec::<AttributeShell>::new(),
        }
    }

    fn make_header(
        loader: &LoaderId,
        owner: &str,
        super_name: Option<&[u8]>,
        class_sig: Option<&[u8]>,
        ctors: Vec<(&str, u16, Option<&[u8]>)>,
        budget: &mut Budget,
    ) -> ReferenceClassHeader {
        let class_signature = class_sig.map(|raw| {
            let parsed = jarde_reader::signature::parse_class_signature(raw, budget).unwrap();
            let proof = jarde_reader::signature::prove_class_signature_erasure(
                &parsed,
                super_name.unwrap_or(b"java/lang/Object"),
                &[],
                budget,
            )
            .unwrap();
            (parsed, proof)
        });
        let class_erasures: &[TypeParameterErasure] = class_signature
            .as_ref()
            .map_or(&[], |(_, proof)| proof.type_parameters.as_slice());
        let mut methods = Vec::new();
        let mut method_sigs = Vec::new();
        for (desc, flags, sig) in ctors {
            methods.push(ctor(desc, flags));
            if let Some(raw) = sig {
                let parsed = jarde_reader::signature::parse_method_signature(raw, budget).unwrap();
                let proof =
                    jarde_reader::signature::prove_method_signature_erasure_with_class_scope(
                        &parsed,
                        desc.as_bytes(),
                        &[],
                        class_erasures,
                        budget,
                    )
                    .unwrap();
                method_sigs.push(Some((parsed, proof)));
            } else {
                method_sigs.push(None);
            }
        }
        ReferenceClassHeader {
            loader: loader.clone(),
            definition: def(owner),
            flags: ACC_PUBLIC,
            super_name: super_name.map(Vec::from),
            interfaces: Vec::new(),
            fields: Vec::new(),
            generic_signatures: Some(Arc::new(GenericHeaderSignatures {
                class: class_signature,
                fields: Vec::new(),
                methods: method_sigs,
            })),
            methods,
        }
    }

    struct Env {
        loader: LoaderId,
        headers: BTreeMap<(String, Vec<u8>), ReferenceClassHeader>,
    }

    impl Env {
        fn new(budget: &mut Budget) -> Self {
            let loader = LoaderId("app".to_owned());
            let mut env = Self {
                loader: loader.clone(),
                headers: BTreeMap::new(),
            };
            env.add(
                b"java/lang/Object",
                make_header(
                    &loader,
                    "java/lang/Object",
                    None,
                    None,
                    vec![("()V", ACC_PUBLIC, None)],
                    budget,
                ),
            );
            env.add(
                b"java/lang/Number",
                make_header(
                    &loader,
                    "java/lang/Number",
                    Some(b"java/lang/Object"),
                    None,
                    vec![("()V", ACC_PUBLIC, None)],
                    budget,
                ),
            );
            env.add(
                b"java/lang/Double",
                make_header(
                    &loader,
                    "java/lang/Double",
                    Some(b"java/lang/Number"),
                    None,
                    vec![("(D)V", ACC_PUBLIC, None)],
                    budget,
                ),
            );
            env.add(
                b"java/lang/String",
                make_header(
                    &loader,
                    "java/lang/String",
                    Some(b"java/lang/Object"),
                    None,
                    vec![("()V", ACC_PUBLIC, None)],
                    budget,
                ),
            );
            env.add(
                b"java/util/Comparator",
                make_header(
                    &loader,
                    "java/util/Comparator",
                    Some(b"java/lang/Object"),
                    Some(b"<T:Ljava/lang/Object;>Ljava/lang/Object;"),
                    vec![],
                    budget,
                ),
            );
            env
        }

        fn add(&mut self, owner: &[u8], header: ReferenceClassHeader) {
            self.headers
                .insert((header.loader.0.clone(), owner.to_vec()), header);
        }

        fn class_node(
            &self,
            types: &mut DeclaredGenericTypes,
            owner: &[u8],
            args: Vec<usize>,
            budget: &mut Budget,
        ) -> usize {
            let header = &self.headers[&(self.loader.0.clone(), owner.to_vec())];
            intern(
                types,
                Ty::Reference {
                    declaration: ResolvedMemberRef {
                        loader: header.loader.clone(),
                        definition: header.definition.clone(),
                        member: SymbolRef::Class {
                            owner: JvmBytes(owner.to_vec()),
                        },
                    },
                    arguments: args,
                },
                budget,
            )
            .unwrap()
        }

        fn ctor_ref(&self, owner: &[u8], descriptor: &[u8]) -> ResolvedMemberRef {
            let header = &self.headers[&(self.loader.0.clone(), owner.to_vec())];
            ResolvedMemberRef {
                loader: header.loader.clone(),
                definition: header.definition.clone(),
                member: SymbolRef::Method {
                    owner: JvmBytes(owner.to_vec()),
                    name: JvmBytes(b"<init>".to_vec()),
                    descriptor: JvmBytes(descriptor.to_vec()),
                },
            }
        }
    }

    impl RecoveryHeaders for Env {
        type Error = jarde_reader::error::Error;

        fn caller_loader(&self) -> &LoaderId {
            &self.loader
        }

        fn selected_from(
            &mut self,
            loader: &LoaderId,
            owner: &[u8],
            _budget: &mut Budget,
        ) -> Result<DependencyResult<ReferenceClassHeader>> {
            Ok(self
                .headers
                .get(&(loader.0.clone(), owner.to_vec()))
                .cloned()
                .map_or(DependencyResult::Missing, DependencyResult::Found))
        }

        fn selected_generic_from(
            &mut self,
            loader: &LoaderId,
            owner: &[u8],
            budget: &mut Budget,
        ) -> Result<DependencyResult<ReferenceClassHeader>> {
            self.selected_from(loader, owner, budget)
        }

        fn resolve_member(
            &mut self,
            symbol: &SymbolRef,
            _use_kind: jarde_jvm::resolver::ReferenceUse,
            _budget: &mut Budget,
        ) -> Result<DependencyResult<ResolvedMemberRef>> {
            let SymbolRef::Method {
                owner,
                name,
                descriptor,
            } = symbol
            else {
                return Ok(DependencyResult::Missing);
            };
            let Some(header) = self.headers.get(&(self.loader.0.clone(), owner.0.clone())) else {
                return Ok(DependencyResult::Missing);
            };
            if header
                .methods
                .iter()
                .any(|m| m.name.raw() == name && m.descriptor.raw() == descriptor)
            {
                Ok(DependencyResult::Found(ResolvedMemberRef {
                    loader: header.loader.clone(),
                    definition: header.definition.clone(),
                    member: symbol.clone(),
                }))
            } else {
                Ok(DependencyResult::Missing)
            }
        }

        fn platform_unprovided(&mut self, _owner: &[u8], _budget: &mut Budget) -> Result<bool> {
            Ok(false)
        }
    }

    #[test]
    fn constructor_overload_inventory_does_not_inherit_grandparent_and_enforces_jls_6_6_access() {
        let mut budget = Budget::new(limits());
        let mut env = Env::new(&mut budget);
        let loader = env.loader.clone();

        // Range<T> with package-private Range(T, T, Comparator<T>)
        env.add(
            b"pkg/Range",
            make_header(
                &loader,
                "pkg/Range",
                Some(b"java/lang/Object"),
                Some(b"<T:Ljava/lang/Object;>Ljava/lang/Object;"),
                vec![(
                    "(Ljava/lang/Object;Ljava/lang/Object;Ljava/util/Comparator;)V",
                    0, // package-private
                    Some(b"(TT;TT;Ljava/util/Comparator<TT;>;)V"),
                )],
                &mut budget,
            ),
        );
        // NumberRange<N extends Number> extends Range<N> with public NumberRange(N, N, Comparator<N>)
        env.add(
            b"pkg/NumberRange",
            make_header(
                &loader,
                "pkg/NumberRange",
                Some(b"pkg/Range"),
                Some(b"<N:Ljava/lang/Number;>Lpkg/Range<TN;>;"),
                vec![(
                    "(Ljava/lang/Number;Ljava/lang/Number;Ljava/util/Comparator;)V",
                    ACC_PUBLIC,
                    Some(b"(TN;TN;Ljava/util/Comparator<TN;>;)V"),
                )],
                &mut budget,
            ),
        );
        // DoubleRange extends NumberRange<Double>
        env.add(
            b"pkg/DoubleRange",
            make_header(
                &loader,
                "pkg/DoubleRange",
                Some(b"pkg/NumberRange"),
                Some(b"Lpkg/NumberRange<Ljava/lang/Double;>;"),
                vec![("(Ljava/lang/Double;Ljava/lang/Double;)V", ACC_PRIVATE, None)],
                &mut budget,
            ),
        );
        // Cross-package subclass of Range<Double> trying to invoke package-private Range.<init>
        env.add(
            b"other/ForeignRange",
            make_header(
                &loader,
                "other/ForeignRange",
                Some(b"pkg/Range"),
                Some(b"Lpkg/Range<Ljava/lang/Double;>;"),
                vec![("(Ljava/lang/Double;Ljava/lang/Double;)V", ACC_PUBLIC, None)],
                &mut budget,
            ),
        );

        // 1. DoubleRange -> NumberRange<Double> -> Range<Double>: Range.<init> MUST NOT collide!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(
                    b"pkg/DoubleRange",
                    b"(Ljava/lang/Double;Ljava/lang/Double;)V",
                )),
                ..DeclaredGenericTypes::default()
            };
            let this_node = env.class_node(&mut types, b"pkg/DoubleRange", vec![], &mut budget);
            let dbl = env.class_node(&mut types, b"java/lang/Double", vec![], &mut budget);
            let target = env.ctor_ref(
                b"pkg/NumberRange",
                b"(Ljava/lang/Number;Ljava/lang/Number;Ljava/util/Comparator;)V",
            );
            let DependencyResult::Found(member) =
                declared_member_types(&mut types, this_node, &target, 4, &mut env, &mut budget)
                    .unwrap()
            else {
                panic!("expected NumberRange<Double>.<init> member types");
            };
            let DeclaredGenericMemberTypes::Method { application, .. } = member else {
                unreachable!()
            };
            let plan = plan_declared_call_binding(
                &mut types,
                &member,
                application,
                &[
                    CallArgument::Type(dbl),
                    CallArgument::Type(dbl),
                    CallArgument::Null,
                ],
                &mut env,
                &mut budget,
            )
            .unwrap();
            let DependencyResult::Found(Some(plan)) = plan else {
                panic!("DoubleRange super(Double, Double, null) must plan without collision");
            };
            assert_eq!(plan.len(), 3);
            assert!(plan.iter().all(|arg| !arg.cast_to_formal));
            assert_eq!(plan[2].source, DeclaredCallArgumentSource::NullLiteral);
        }

        // 2. NumberRange -> Range: same-package package-private super(...) MUST succeed!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(
                    b"pkg/NumberRange",
                    b"(Ljava/lang/Number;Ljava/lang/Number;Ljava/util/Comparator;)V",
                )),
                ..DeclaredGenericTypes::default()
            };
            let dbl = env.class_node(&mut types, b"java/lang/Double", vec![], &mut budget);
            let this_node = env.class_node(&mut types, b"pkg/NumberRange", vec![dbl], &mut budget);
            let comp_dbl =
                env.class_node(&mut types, b"java/util/Comparator", vec![dbl], &mut budget);
            let target = env.ctor_ref(
                b"pkg/Range",
                b"(Ljava/lang/Object;Ljava/lang/Object;Ljava/util/Comparator;)V",
            );
            let DependencyResult::Found(member) =
                declared_member_types(&mut types, this_node, &target, 4, &mut env, &mut budget)
                    .unwrap()
            else {
                panic!("expected Range<Double>.<init> member types");
            };
            let DeclaredGenericMemberTypes::Method { application, .. } = member else {
                unreachable!()
            };
            let plan = plan_declared_call_binding(
                &mut types,
                &member,
                application,
                &[
                    CallArgument::Type(dbl),
                    CallArgument::Type(dbl),
                    CallArgument::Type(comp_dbl),
                ],
                &mut env,
                &mut budget,
            )
            .unwrap();
            assert!(matches!(plan, DependencyResult::Found(Some(_))));
        }

        // 3. Cross-package subclass calling package-private Range.<init> MUST refuse Found(None)!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(
                    b"other/ForeignRange",
                    b"(Ljava/lang/Double;Ljava/lang/Double;)V",
                )),
                ..DeclaredGenericTypes::default()
            };
            let this_node = env.class_node(&mut types, b"other/ForeignRange", vec![], &mut budget);
            let dbl = env.class_node(&mut types, b"java/lang/Double", vec![], &mut budget);
            let target = env.ctor_ref(
                b"pkg/Range",
                b"(Ljava/lang/Object;Ljava/lang/Object;Ljava/util/Comparator;)V",
            );
            let DependencyResult::Found(member) =
                declared_member_types(&mut types, this_node, &target, 4, &mut env, &mut budget)
                    .unwrap()
            else {
                panic!("expected member types");
            };
            let DeclaredGenericMemberTypes::Method { application, .. } = member else {
                unreachable!()
            };
            let plan = plan_declared_call_binding(
                &mut types,
                &member,
                application,
                &[
                    CallArgument::Type(dbl),
                    CallArgument::Type(dbl),
                    CallArgument::Null,
                ],
                &mut env,
                &mut budget,
            )
            .unwrap();
            assert!(
                matches!(plan, DependencyResult::Found(None)),
                "cross-package package-private super(...) must be refused"
            );
        }
    }

    #[test]
    fn constructor_protected_cross_package_overloaded_null_raw_super_and_varargs_guards() {
        let mut budget = Budget::new(limits());
        let mut env = Env::new(&mut budget);
        let loader = env.loader.clone();

        // Overloaded parent with protected (T, Comparator<T>), protected (T, String),
        // private (T, Object) (inaccessible competitor!), and package-private (T, Number) (cross-pkg inaccessible!).
        env.add(
            b"base/OverParent",
            make_header(
                &loader,
                "base/OverParent",
                Some(b"java/lang/Object"),
                Some(b"<T:Ljava/lang/Number;>Ljava/lang/Object;"),
                vec![
                    (
                        "(Ljava/lang/Number;Ljava/util/Comparator;)V",
                        ACC_PROTECTED,
                        Some(b"(TT;Ljava/util/Comparator<TT;>;)V"),
                    ),
                    (
                        "(Ljava/lang/Number;Ljava/lang/String;)V",
                        ACC_PROTECTED,
                        Some(b"(TT;Ljava/lang/String;)V"),
                    ),
                    (
                        "(Ljava/lang/Number;Ljava/lang/Object;)V",
                        ACC_PRIVATE,
                        Some(b"(TT;Ljava/lang/Object;)V"),
                    ),
                    (
                        "(Ljava/lang/Number;Ljava/lang/Number;)V",
                        0, // package-private, inaccessible from `sub/*`
                        Some(b"(TT;TT;)V"),
                    ),
                ],
                &mut budget,
            ),
        );
        env.add(
            b"sub/Child",
            make_header(
                &loader,
                "sub/Child",
                Some(b"base/OverParent"),
                Some(b"Lbase/OverParent<Ljava/lang/Double;>;"),
                vec![("(Ljava/lang/Double;)V", ACC_PUBLIC, None)],
                &mut budget,
            ),
        );
        // Raw superclass child: `class RawChild extends OverParent` (no class Signature!)
        env.add(
            b"sub/RawChild",
            make_header(
                &loader,
                "sub/RawChild",
                Some(b"base/OverParent"),
                None,
                vec![("(Ljava/lang/Double;)V", ACC_PUBLIC, None)],
                &mut budget,
            ),
        );
        // Varargs parent constructor must refuse
        env.add(
            b"base/VarParent",
            make_header(
                &loader,
                "base/VarParent",
                Some(b"java/lang/Object"),
                Some(b"<T:Ljava/lang/Number;>Ljava/lang/Object;"),
                vec![
                    ("(Ljava/lang/Number;)V", ACC_PUBLIC, Some(b"(TT;)V")),
                    (
                        "([Ljava/lang/Number;)V",
                        ACC_PUBLIC | ACC_VARARGS,
                        Some(b"([TT;)V"),
                    ),
                ],
                &mut budget,
            ),
        );
        env.add(
            b"sub/VarChild",
            make_header(
                &loader,
                "sub/VarChild",
                Some(b"base/VarParent"),
                Some(b"Lbase/VarParent<Ljava/lang/Double;>;"),
                vec![("(Ljava/lang/Double;)V", ACC_PUBLIC, None)],
                &mut budget,
            ),
        );
        // Generic constructor `<U>` must refuse
        env.add(
            b"base/GenCtorParent",
            make_header(
                &loader,
                "base/GenCtorParent",
                Some(b"java/lang/Object"),
                Some(b"<T:Ljava/lang/Number;>Ljava/lang/Object;"),
                vec![(
                    "(Ljava/lang/Number;Ljava/lang/Object;)V",
                    ACC_PUBLIC,
                    Some(b"<U:Ljava/lang/Object;>(TT;TU;)V"),
                )],
                &mut budget,
            ),
        );
        env.add(
            b"sub/GenCtorChild",
            make_header(
                &loader,
                "sub/GenCtorChild",
                Some(b"base/GenCtorParent"),
                Some(b"Lbase/GenCtorParent<Ljava/lang/Double;>;"),
                vec![("(Ljava/lang/Double;)V", ACC_PUBLIC, None)],
                &mut budget,
            ),
        );

        // 1. Cross-package protected overloaded super(x, null) -> casts position 1 to Comparator<Double>!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(b"sub/Child", b"(Ljava/lang/Double;)V")),
                ..DeclaredGenericTypes::default()
            };
            let this_node = env.class_node(&mut types, b"sub/Child", vec![], &mut budget);
            let dbl = env.class_node(&mut types, b"java/lang/Double", vec![], &mut budget);
            let target = env.ctor_ref(
                b"base/OverParent",
                b"(Ljava/lang/Number;Ljava/util/Comparator;)V",
            );
            let DependencyResult::Found(member) =
                declared_member_types(&mut types, this_node, &target, 3, &mut env, &mut budget)
                    .unwrap()
            else {
                panic!("expected OverParent<Double>.<init> member types");
            };
            let DeclaredGenericMemberTypes::Method { application, .. } = member else {
                unreachable!()
            };
            let DependencyResult::Found(Some(plan)) = plan_declared_call_binding(
                &mut types,
                &member,
                application,
                &[CallArgument::Type(dbl), CallArgument::Null],
                &mut env,
                &mut budget,
            )
            .unwrap() else {
                panic!("protected overloaded super(x, null) must plan cast disambiguation");
            };
            assert_eq!(plan.len(), 2);
            assert!(!plan[0].cast_to_formal);
            assert_eq!(plan[1].source, DeclaredCallArgumentSource::NullLiteral);
            assert!(plan[1].cast_to_formal);
        }

        // 2. Raw superclass preserves JLS §4.8 raw erasure: parameters are [Number, Comparator], not [Double, Comparator<Double>]!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(b"sub/RawChild", b"(Ljava/lang/Double;)V")),
                ..DeclaredGenericTypes::default()
            };
            let this_node = env.class_node(&mut types, b"sub/RawChild", vec![], &mut budget);
            let num = env.class_node(&mut types, b"java/lang/Number", vec![], &mut budget);
            let raw_comp = env.class_node(&mut types, b"java/util/Comparator", vec![], &mut budget);
            let target = env.ctor_ref(
                b"base/OverParent",
                b"(Ljava/lang/Number;Ljava/util/Comparator;)V",
            );
            let DependencyResult::Found(DeclaredGenericMemberTypes::Method {
                parameters,
                erased_parameters,
                ..
            }) = declared_member_types(&mut types, this_node, &target, 3, &mut env, &mut budget)
                .unwrap()
            else {
                panic!("expected raw OverParent.<init> member types");
            };
            assert_eq!(parameters, vec![num, raw_comp]);
            assert_eq!(parameters, erased_parameters);
        }

        // 3. ACC_VARARGS parent constructor refuses!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(b"sub/VarChild", b"(Ljava/lang/Double;)V")),
                ..DeclaredGenericTypes::default()
            };
            let this_node = env.class_node(&mut types, b"sub/VarChild", vec![], &mut budget);
            let dbl = env.class_node(&mut types, b"java/lang/Double", vec![], &mut budget);
            let target = env.ctor_ref(b"base/VarParent", b"(Ljava/lang/Number;)V");
            let DependencyResult::Found(member) =
                declared_member_types(&mut types, this_node, &target, 3, &mut env, &mut budget)
                    .unwrap()
            else {
                panic!("expected VarParent.<init> member types");
            };
            let DeclaredGenericMemberTypes::Method { application, .. } = member else {
                unreachable!()
            };
            let plan = plan_declared_call_binding(
                &mut types,
                &member,
                application,
                &[CallArgument::Type(dbl)],
                &mut env,
                &mut budget,
            )
            .unwrap();
            assert!(matches!(plan, DependencyResult::Found(None)));
        }

        // 4. Generic constructor `<U>` refuses!
        {
            let mut types = DeclaredGenericTypes {
                declaration: Some(env.ctor_ref(b"sub/GenCtorChild", b"(Ljava/lang/Double;)V")),
                ..DeclaredGenericTypes::default()
            };
            let this_node = env.class_node(&mut types, b"sub/GenCtorChild", vec![], &mut budget);
            let target = env.ctor_ref(
                b"base/GenCtorParent",
                b"(Ljava/lang/Number;Ljava/lang/Object;)V",
            );
            let member =
                declared_member_types(&mut types, this_node, &target, 3, &mut env, &mut budget)
                    .unwrap();
            assert!(matches!(member, DependencyResult::Unknown));
        }
    }
}
