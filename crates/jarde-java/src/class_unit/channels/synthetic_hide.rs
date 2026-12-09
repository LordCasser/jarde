//! Whether one synthetic member may leave the class text.

use std::collections::{BTreeSet, HashSet, VecDeque};

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::AnalysisStage;
use jarde_jvm::method_ir::MethodIr;
use jarde_jvm::resolver::ReadReason;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    CpEntryFacts, CpEntryKind, DescriptorKind, cp_entry, descriptor_facts,
};
use jarde_reader::error::Result;
use jarde_reader::model::{
    ArchiveNameBytes, ContainerId, ContainerOrigin, Diagnostic, DiagnosticSeverity,
    ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, Provenance,
};
use jarde_reader::view::{
    LoadRoot, LoaderId, MultiReleasePolicy, PhysicalScope, RuntimeUncertainty,
};

use crate::bridge::ClassSourceBridgeProof;
use crate::generic_source_proof::{
    MemberRefSource, MemberUseScan, SameClassInvokeUse, SameClassMemberRef,
};
use crate::port::RecoveryFactPort;
use crate::report::ClassSourceArrayConstructorCandidate;

pub mod bridge_channel;
pub mod helper_projections;

pub use bridge_channel::{
    BridgeAdmissionEnvironment, BridgeHeaderLookup, OuterSuperBridgeClosureInput,
    OuterSuperSourceBindingInput, StagedBridgeCommit, bridge_admission_reference_header,
    direct_member_bridge_invocation, prove_outer_super_bridge_use_closure,
    prove_outer_super_source_binding,
};
pub(crate) use bridge_channel::{BridgeEvaluationInput, evaluate_and_stage_class_source_bridges};
pub(crate) use helper_projections::stage_array_constructor_projections;
pub use helper_projections::{
    HelperDraftKind, HelperMethodAst, HelperProjectionInput, HelperProjectionOutput,
    StagedHelperDraft, stage_lambda_companion_projections,
};

/// Which proven forwarding form one admitted class-source bridge takes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BridgeForwardKind {
    /// Same-class covariant or parameter-cast forward (`invokevirtual this.m(...)`).
    SameClassForward {
        /// Direct parent/interface owner and, when inherited transitively, its declaring owner.
        inherited_contract_owners: Vec<JvmBytes>,
    },
    /// Package-private direct superclass visibility forward (`invokespecial DirectSuper.m(...)`).
    VisibilityForward {
        /// Direct superclass internal name (`facts.super_class`).
        direct_super_owner: JvmBytes,
        /// Declaring superclass internal name resolved via `invokespecial`.
        declaring_super_owner: JvmBytes,
    },
}

/// Proof-derived metadata for an admitted bridge consumed by the root facade's closure and census
/// checks without widening [`ClassSourceBridgeProof`]'s public serialized report shape.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmittedBridgeDetail {
    pub kind: BridgeForwardKind,
    /// Parameter cast target internal names from the bridge candidate.
    pub parameter_cast_types: Vec<JvmBytes>,
    /// Internal exception class names declared in the bridge's `Exceptions` attribute.
    pub bridge_exceptions: Vec<JvmBytes>,
}

/// One bridge admission outcome paired with its proof-derived detail when admitted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EvaluatedClassSourceBridge {
    pub proof: ClassSourceBridgeProof,
    pub detail: Option<AdmittedBridgeDetail>,
}

const ROOT_CONTAINER: &str = "root";

/// Result of collecting a bounded member-use closure over a set of physical methods through
/// [`RecoveryFactPort`].
///
/// Only [`MemberUseClosure::Ready`] may feed a synthetic-hide predicate; [`MemberUseClosure::Incomplete`]
/// keeps every synthetic member declared.
pub enum MemberUseClosure {
    Ready(Vec<MemberUseScan>),
    Incomplete,
}

/// Whether the observable environment is a single closed JAR without external classpath domains,
/// providers, parent loader delegation, runtime uncertainty, multi-release overlays, or a narrowed
/// physical scope.
///
/// An open scope can hide callers outside the scanned artifact, so synthetic-member hiding and
/// closed-scope bridge/fold censuses are refused whenever this returns `false`.
pub fn environment_is_closed_jar(
    snapshot_count: usize,
    environment: &ResolutionEnvironment,
) -> bool {
    let domain = &environment.runtime.load_domain;
    let scope_covers_jar = match &environment.runtime.physical.scope {
        PhysicalScope::SnapshotAll => true,
        PhysicalScope::ArtifactTree { root_container } => root_container.0 == ROOT_CONTAINER,
    };
    snapshot_count == 1
        && scope_covers_jar
        && environment.domains.len() == 1
        && environment.providers.is_empty()
        && domain.parent_loader.is_none()
        && domain.external_override == RuntimeUncertainty::None
        && domain.runtime_transformation == RuntimeUncertainty::None
        && domain.roots.len() == 1
        && domain.roots[0]
            == (LoadRoot::Container {
                origin: ContainerOrigin {
                    snapshot: environment.runtime.physical.snapshot.clone(),
                    root_container: ContainerId(ROOT_CONTAINER.to_owned()),
                    steps: Vec::new(),
                },
                prefix: ArchiveNameBytes(Vec::new()),
            })
        && matches!(
            environment.runtime.profile.multi_release,
            MultiReleasePolicy::Disabled
        )
}

/// Collect one complete [`MemberUseScan`] for every physical method in `members` through `port`.
///
/// Existing complete scans in `existing` are reused when their bootstrap coverage satisfies
/// `capture_bootstrap`. When `capture_bootstrap` is `true`, each distinct defining class has its
/// `BootstrapMethods` table scanned at most once. Any incomplete analysis, missing `Code`, or
/// partial scan returns `Ok(MemberUseClosure::Incomplete)`; port errors (including budget and
/// cancellation stops) propagate verbatim through `Err`.
#[allow(clippy::too_many_arguments)]
pub fn collect_member_use_scans<P: RecoveryFactPort>(
    port: &mut P,
    loader: &LoaderId,
    stages: &[AnalysisStage],
    members: &[PhysicalMethodId],
    existing: &[MemberUseScan],
    capture_bootstrap: bool,
    budget: &mut Budget,
) -> std::result::Result<MemberUseClosure, P::Error> {
    let mut bootstrap_captured_owners: HashSet<PhysicalDefinitionId> = HashSet::new();
    if capture_bootstrap {
        for scan in existing {
            if scan.complete
                && scan.bootstrap_captured
                && let Some(member) = &scan.member
            {
                bootstrap_captured_owners.insert(member.owner.clone());
            }
        }
    }

    let mut scans = Vec::with_capacity(members.len());
    for identity in members {
        let need_bootstrap_for_owner =
            capture_bootstrap && !bootstrap_captured_owners.contains(&identity.owner);
        if let Some(scan) = existing.iter().find(|scan| {
            scan.complete
                && scan.member.as_ref() == Some(identity)
                && (!need_bootstrap_for_owner || scan.bootstrap_captured)
        }) {
            if scan.bootstrap_captured {
                bootstrap_captured_owners.insert(identity.owner.clone());
            }
            scans.push(scan.clone());
            continue;
        }
        match port.demand_member_use_scan(
            loader,
            identity,
            stages,
            ReadReason::RequestedDefinition,
            need_bootstrap_for_owner,
            false,
            budget,
        )? {
            Some(scan) if scan.complete && scan.member.as_ref() == Some(identity) => {
                if scan.bootstrap_captured {
                    bootstrap_captured_owners.insert(identity.owner.clone());
                }
                scans.push(scan);
            }
            _ => return Ok(MemberUseClosure::Incomplete),
        }
    }
    Ok(MemberUseClosure::Ready(scans))
}

fn invoke_targets_member(
    invoke: &SameClassInvokeUse,
    owner: &[u8],
    member: &PhysicalMethodId,
) -> bool {
    invoke.owner.as_slice() == owner
        && invoke.name.as_slice() == member.name.0.as_slice()
        && invoke.descriptor.as_slice() == member.descriptor.0.as_slice()
}

fn member_ref_targets_method(
    reference: &SameClassMemberRef,
    owner: &[u8],
    member: &PhysicalMethodId,
) -> bool {
    reference.method
        && reference.owner.as_slice() == owner
        && reference.name.as_slice() == member.name.0.as_slice()
        && reference.descriptor.as_slice() == member.descriptor.0.as_slice()
}

/// Core closure predicate shared by all synthetic-hide channels.
///
/// Requires a non-empty slice where every scan finished completely on a known physical member,
/// every direct invoke targeting `(owner, member)` is in `allowed`, and no residual `MethodHandle`
/// (`ldc` always; `BootstrapMethods` when `check_bootstrap_refs` is true) targets `(owner, member)`.
fn member_uses_closed(
    scans: &[MemberUseScan],
    owner: &[u8],
    member: &PhysicalMethodId,
    allowed: &[(PhysicalMethodId, u32)],
    check_bootstrap_refs: bool,
) -> bool {
    if scans.is_empty()
        || scans
            .iter()
            .any(|scan| !scan.complete || scan.member.is_none())
    {
        return false;
    }
    let invokes_closed = scans.iter().flat_map(|scan| &scan.invokes).all(|invoke| {
        !invoke_targets_member(invoke, owner, member)
            || allowed
                .iter()
                .any(|(caller, bci)| caller == &invoke.physical_caller && *bci == invoke.bci)
    });
    if !invokes_closed {
        return false;
    }
    // `ldc MethodHandle` references are always checked for every synthetic channel, even when
    // `scan.bootstrap_captured` is true. `BootstrapMethods` handles are checked for bridges and
    // accessors; for lambda companions and array helpers their own `invokedynamic` bootstrap
    // handle is proved exclusive by the lambda/array site census.
    scans.iter().all(|scan| {
        scan.member_refs.iter().all(|reference| {
            if !check_bootstrap_refs && reference.source == MemberRefSource::BootstrapMethod {
                return true;
            }
            !member_ref_targets_method(reference, owner, member)
        })
    })
}

/// `true` only when every supplied scan finished on a known member, every direct call of
/// `helper` is one of `allowed`, and no `ldc MethodHandle` targets `helper`.
pub fn lambda_companion_may_hide(
    scans: &[MemberUseScan],
    helper_owner: &[u8],
    helper: &PhysicalMethodId,
    allowed: &[(PhysicalMethodId, u32)],
) -> bool {
    member_uses_closed(scans, helper_owner, helper, allowed, false)
}

/// `true` only when every supplied scan finished on a known member, every direct call of
/// `bridge` is one of `allowed`, and no `MethodHandle` targets `bridge`.
pub fn access_bridge_may_hide(
    scans: &[MemberUseScan],
    bridge_owner: &[u8],
    bridge: &PhysicalMethodId,
    allowed: &[(PhysicalMethodId, u32)],
) -> bool {
    member_uses_closed(scans, bridge_owner, bridge, allowed, true)
}

/// Array-constructor helper omission. Same closure as [`lambda_companion_may_hide`].
pub fn array_helper_may_omit(
    scans: &[MemberUseScan],
    helper_owner: &[u8],
    helper: &PhysicalMethodId,
    allowed: &[(PhysicalMethodId, u32)],
) -> bool {
    member_uses_closed(scans, helper_owner, helper, allowed, false)
}

/// `true` only when every supplied scan finished on a known member and no direct call or
/// `MethodHandle` names `bridge`.
pub fn covariant_bridge_may_hide(
    scans: &[MemberUseScan],
    bridge_owner: &[u8],
    bridge: &PhysicalMethodId,
) -> bool {
    member_uses_closed(scans, bridge_owner, bridge, &[], true)
}

/// Standard Java SE 8 `rt.jar` package prefixes. Unlike a blanket `javax/` check, this excludes
/// third-party EE packages such as `javax/servlet/`, `javax/persistence/`, or `javax/inject/`,
/// while properly including standard Java SE 8 `org/w3c/dom/`, `org/xml/sax/`, `org/ietf/jgss/`,
/// and `org/omg/` packages.
const JAVA_SE8_PLATFORM_PREFIXES: &[&str] = &[
    "java/",
    "javax/accessibility/",
    "javax/activation/",
    "javax/activity/",
    "javax/annotation/",
    "javax/crypto/",
    "javax/imageio/",
    "javax/jws/",
    "javax/lang/",
    "javax/management/",
    "javax/naming/",
    "javax/net/",
    "javax/print/",
    "javax/rmi/",
    "javax/script/",
    "javax/security/",
    "javax/smartcardio/",
    "javax/sound/",
    "javax/sql/",
    "javax/swing/",
    "javax/tools/",
    "javax/transaction/",
    "javax/xml/",
    "org/ietf/jgss/",
    "org/omg/",
    "org/w3c/dom/",
    "org/xml/sax/",
    "jdk/",
    "sun/",
];

fn is_java_se8_platform_class(internal: &str) -> bool {
    JAVA_SE8_PLATFORM_PREFIXES
        .iter()
        .any(|prefix| internal.starts_with(prefix))
}

fn push_descriptor_object_names(
    descriptor: &[u8],
    kind: DescriptorKind,
    out: &mut Vec<Vec<u8>>,
) -> Option<()> {
    let parsed = descriptor_facts(descriptor, kind).ok()?;
    for component in parsed.components() {
        if let Some(name) = component.object_name() {
            out.push(name.0.clone());
        }
    }
    Some(())
}

/// Extract every internal class name referenced by a class's constant pool (`Class`,
/// `NameAndType`, `MethodType`) and its declared field/method descriptors.
///
/// Returns `None` when any descriptor fails to parse so callers fail closed instead of treating an
/// unreadable reference as absent.
pub fn collect_referenced_class_names(
    pool: &[CpEntryFacts],
    field_descriptors: &[&[u8]],
    method_descriptors: &[&[u8]],
) -> Option<Vec<Vec<u8>>> {
    let mut referenced = Vec::new();
    for entry in pool {
        match &entry.kind {
            CpEntryKind::Class { name, .. } => referenced.push(name.0.clone()),
            CpEntryKind::MethodType { descriptor, .. } => {
                push_descriptor_object_names(
                    &descriptor.0,
                    DescriptorKind::Method,
                    &mut referenced,
                )?;
            }
            CpEntryKind::NameAndType { descriptor, .. } => {
                let kind = if descriptor.0.starts_with(b"(") {
                    DescriptorKind::Method
                } else {
                    DescriptorKind::Field
                };
                push_descriptor_object_names(&descriptor.0, kind, &mut referenced)?;
            }
            _ => {}
        }
    }
    for descriptor in field_descriptors {
        push_descriptor_object_names(descriptor, DescriptorKind::Field, &mut referenced)?;
    }
    for descriptor in method_descriptors {
        push_descriptor_object_names(descriptor, DescriptorKind::Method, &mut referenced)?;
    }
    Some(referenced)
}

/// Extract every internal class name referenced by one proved bridge: its own descriptor, its
/// target's descriptor, its parameter cast types, its declared `Exceptions`, and its resolved
/// inherited contract owner(s).
///
/// Returns `None` when either method descriptor fails to parse so callers fail closed instead of
/// treating an unreadable reference as absent.
pub fn collect_bridge_referenced_class_names(
    bridge_descriptor: &[u8],
    target_descriptor: &[u8],
    parameter_cast_types: &[&[u8]],
    bridge_exceptions: &[&[u8]],
    inherited_contract_owners: &[&[u8]],
) -> Option<Vec<Vec<u8>>> {
    let mut referenced = Vec::new();
    push_descriptor_object_names(bridge_descriptor, DescriptorKind::Method, &mut referenced)?;
    push_descriptor_object_names(target_descriptor, DescriptorKind::Method, &mut referenced)?;
    for ty in parameter_cast_types {
        referenced.push((*ty).to_vec());
    }
    for exception in bridge_exceptions {
        referenced.push((*exception).to_vec());
    }
    for owner in inherited_contract_owners {
        referenced.push((*owner).to_vec());
    }
    Some(referenced)
}

/// `true` when every referenced class is a Java SE 8 platform class, a primitive array, or one
/// `present` name.
///
/// A leading run of `[` is an array: `L...;` checks only the internal name before `;`, and a
/// primitive component such as `I` names no class. `referenced` is Modified UTF-8 and `present` is
/// standard UTF-8; both are compared as Unicode. A referenced name that does not decode is absent.
pub fn referenced_classes_are_present(
    referenced: &[impl AsRef<[u8]>],
    present: &[impl AsRef<[u8]>],
) -> bool {
    referenced.iter().all(|name| {
        let name = name.as_ref();
        let mut component = name;
        while let Some((b'[', rest)) = component.split_first() {
            component = rest;
        }
        let internal = if name.first() == Some(&b'[') {
            if component.is_empty()
                || matches!(
                    component,
                    b"B" | b"C" | b"D" | b"F" | b"I" | b"J" | b"S" | b"Z"
                )
            {
                return true;
            }
            if let Some(object) = component.strip_prefix(b"L") {
                let Some(end) = object.iter().position(|byte| *byte == b';') else {
                    return false;
                };
                &object[..end]
            } else {
                component
            }
        } else {
            name
        };
        let Some(internal) = JvmBytes(internal.to_vec()).to_unicode() else {
            return false;
        };
        is_java_se8_platform_class(&internal)
            || present
                .iter()
                .any(|item| std::str::from_utf8(item.as_ref()).is_ok_and(|text| text == internal))
    })
}

/// Shared same-class member-use census state cached across array-helper, lambda-companion, and
/// covariant-bridge omission passes.
pub enum SameClassMemberUses {
    Unknown,
    Ready {
        scans: Vec<MemberUseScan>,
        bootstrap_captured: bool,
    },
    Incomplete,
}

/// Result of attempting to collect same-class member-use scans through a fact port.
pub enum SameClassScanOutcome {
    Ready {
        scans: Vec<MemberUseScan>,
        bootstrap_captured: bool,
    },
    Incomplete,
    Stopped {
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosedJarReferenceWithhold {
    Missing,
    Unreadable,
}

/// Whether one closed jar holds every class its root's constant pool names.
pub enum ClosedJarReferenceCheck {
    Present,
    Withhold(ClosedJarReferenceWithhold),
    Stopped {
        execution: Box<ExecutionReport>,
        diagnostics: Vec<Diagnostic>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CachedClosedJarReferences {
    Present,
    Withhold(ClosedJarReferenceWithhold),
}

/// Result of enumerating all present class names in a closed JAR snapshot.
pub enum ClosedJarPresentClasses {
    Present(Vec<Vec<u8>>),
    Withhold(ClosedJarReferenceWithhold),
    Stopped {
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    },
}

/// Check that every class referenced by one proved bridge is either a Java SE 8 platform class,
/// a primitive array, or present in the closed JAR's class list.
pub fn closed_jar_bridge_references_present(
    proof: &ClassSourceBridgeProof,
    detail: &AdmittedBridgeDetail,
    present_classes: &[Vec<u8>],
) -> bool {
    let Some(target) = proof.target.as_ref() else {
        return false;
    };
    let parameter_cast_types: Vec<&[u8]> = detail
        .parameter_cast_types
        .iter()
        .map(|ty| ty.0.as_slice())
        .collect();
    let bridge_exceptions: Vec<&[u8]> = detail
        .bridge_exceptions
        .iter()
        .map(|ex| ex.0.as_slice())
        .collect();
    let inherited_contract_owners: Vec<&[u8]> = match &detail.kind {
        BridgeForwardKind::SameClassForward {
            inherited_contract_owners,
        } => inherited_contract_owners
            .iter()
            .map(|owner| owner.0.as_slice())
            .collect(),
        BridgeForwardKind::VisibilityForward {
            direct_super_owner,
            declaring_super_owner,
        } => {
            let mut owners = vec![direct_super_owner.0.as_slice()];
            if declaring_super_owner != direct_super_owner {
                owners.push(declaring_super_owner.0.as_slice());
            }
            owners
        }
    };
    let Some(referenced) = collect_bridge_referenced_class_names(
        &proof.member.descriptor.0,
        &target.descriptor.0,
        &parameter_cast_types,
        &bridge_exceptions,
        &inherited_contract_owners,
    ) else {
        return false;
    };
    referenced_classes_are_present(&referenced, present_classes)
}

#[derive(Clone, Debug, Default)]
pub struct ArrayHelperUseScan {
    pub complete: bool,
    pub member: Option<PhysicalMethodId>,
    pub direct_calls: Vec<RawMethodCall>,
    pub ldc_handles: Vec<RawMethodReference>,
    pub bootstrap_rows: Vec<ArrayBootstrapRow>,
    pub invokedynamic_sites: Vec<(u32, u16, u16)>,
    pub dynamic_bootstrap_indices: Vec<u16>,
}

/// One ordinary call instruction of a scanned `Code`: the caller is the scan's own `member`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawMethodCall {
    pub bci: u32,
    pub opcode: u8,
    pub interface: bool,
    pub target: RawMethodReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawMethodReference {
    pub owner: JvmBytes,
    pub name: JvmBytes,
    pub descriptor: JvmBytes,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArrayBootstrapRow {
    pub index: u16,
    pub bootstrap: Option<RawMethodReference>,
    pub arguments: Vec<ArrayBootstrapArgument>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ArrayBootstrapArgument {
    MethodHandle {
        cp_index: u16,
        target: RawMethodReference,
    },
    Dynamic {
        bootstrap_index: u16,
    },
    Other,
}

pub fn scan_array_helper_uses(
    ir: &MethodIr,
    capture_bootstrap_table: bool,
    budget: &mut Budget,
) -> Result<Option<ArrayHelperUseScan>> {
    use jarde_reader::classfile::CpEntryKind as K;

    let Some(code) = ir.code() else {
        return Ok(None);
    };
    let Some(declaration) = ir.declaration() else {
        return Ok(Some(ArrayHelperUseScan::default()));
    };
    let instruction_cost = u64::try_from(code.instructions.len()).unwrap_or(u64::MAX);
    let bootstrap_cost = if capture_bootstrap_table {
        ir.bootstrap_methods().iter().fold(0_u64, |sum, bootstrap| {
            sum.saturating_add(1 + u64::try_from(bootstrap.arguments.len()).unwrap_or(u64::MAX))
        })
    } else {
        0
    };
    budget.charge(
        CountedBudgetDimension::IrItems,
        instruction_cost.saturating_add(bootstrap_cost),
    )?;
    let pool = ir.constant_pool();
    let identity = declaration.identity().clone();
    let mut scan = ArrayHelperUseScan {
        complete: code.stopped_at.is_none(),
        member: Some(identity),
        ..ArrayHelperUseScan::default()
    };
    for (instruction, operands) in code.instructions.iter().zip(code.operands()) {
        let opcode = operands.effective_opcode;
        let Some(index) = operands.constant_pool_index else {
            continue;
        };
        let entry = match cp_entry(pool, index) {
            Ok(entry) => entry,
            Err(_) => {
                scan.complete = false;
                continue;
            }
        };
        if (0xb6..=0xb9).contains(&opcode) {
            match method_reference_kind(pool, index) {
                Some((interface, target)) => scan.direct_calls.push(RawMethodCall {
                    bci: instruction.bci,
                    opcode,
                    interface,
                    target,
                }),
                None => scan.complete = false,
            }
        } else if matches!(opcode, 0x12..=0x14) {
            match &entry.kind {
                K::MethodHandle { .. } => {
                    if let Some(target) = method_handle_identity(pool, index) {
                        scan.ldc_handles.push(target);
                    } else {
                        scan.complete = false;
                    }
                }
                K::Dynamic {
                    bootstrap_method_attr_index,
                    ..
                } => {
                    scan.dynamic_bootstrap_indices
                        .push(*bootstrap_method_attr_index);
                }
                _ => {}
            }
        } else if opcode == 0xba {
            match &entry.kind {
                K::InvokeDynamic {
                    bootstrap_method_attr_index,
                    ..
                } => scan.invokedynamic_sites.push((
                    instruction.bci,
                    index,
                    *bootstrap_method_attr_index,
                )),
                _ => scan.complete = false,
            }
        }
    }
    if capture_bootstrap_table {
        for (bootstrap_index, bootstrap) in ir.bootstrap_methods().iter().enumerate() {
            let bootstrap_index = u16::try_from(bootstrap_index).unwrap_or(u16::MAX);
            let bootstrap_handle = method_handle_identity(pool, bootstrap.method_ref);
            if bootstrap_handle.is_none() {
                scan.complete = false;
            }
            let mut arguments = Vec::with_capacity(bootstrap.arguments.len());
            for cp_index in bootstrap.arguments.iter().copied() {
                match cp_entry(pool, cp_index).map(|entry| &entry.kind) {
                    Ok(K::MethodHandle { .. }) => {
                        if let Some(target) = method_handle_identity(pool, cp_index) {
                            arguments
                                .push(ArrayBootstrapArgument::MethodHandle { cp_index, target });
                        } else {
                            scan.complete = false;
                        }
                    }
                    Ok(K::Dynamic {
                        bootstrap_method_attr_index,
                        ..
                    }) => arguments.push(ArrayBootstrapArgument::Dynamic {
                        bootstrap_index: *bootstrap_method_attr_index,
                    }),
                    Ok(_) => arguments.push(ArrayBootstrapArgument::Other),
                    Err(_) => scan.complete = false,
                }
            }
            scan.bootstrap_rows.push(ArrayBootstrapRow {
                index: bootstrap_index,
                bootstrap: bootstrap_handle,
                arguments,
            });
        }
    }
    Ok(Some(scan))
}

fn method_reference_identity(pool: &[CpEntryFacts], index: u16) -> Option<RawMethodReference> {
    method_reference_kind(pool, index).map(|(_, target)| target)
}

fn method_reference_kind(pool: &[CpEntryFacts], index: u16) -> Option<(bool, RawMethodReference)> {
    use jarde_reader::classfile::CpEntryKind as K;
    let (interface, owner, name, descriptor) = match &cp_entry(pool, index).ok()?.kind {
        K::MethodRef {
            owner,
            name,
            descriptor,
            ..
        } => (false, owner, name, descriptor),
        K::InterfaceMethodRef {
            owner,
            name,
            descriptor,
            ..
        } => (true, owner, name, descriptor),
        _ => return None,
    };
    Some((
        interface,
        RawMethodReference {
            owner: owner.clone(),
            name: name.clone(),
            descriptor: descriptor.clone(),
        },
    ))
}

fn method_handle_identity(pool: &[CpEntryFacts], index: u16) -> Option<RawMethodReference> {
    use jarde_reader::classfile::CpEntryKind as K;
    let K::MethodHandle {
        reference_index, ..
    } = &cp_entry(pool, index).ok()?.kind
    else {
        return None;
    };
    method_reference_identity(pool, *reference_index)
}

fn same_raw_method(
    reference: &RawMethodReference,
    candidate: &ClassSourceArrayConstructorCandidate,
) -> bool {
    same_raw_target(
        reference,
        &RawMethodReference {
            owner: candidate.helper_owner.clone(),
            name: candidate.helper.name.clone(),
            descriptor: candidate.helper.descriptor.clone(),
        },
    )
}

pub fn same_raw_target(reference: &RawMethodReference, helper: &RawMethodReference) -> bool {
    reference.owner == helper.owner
        && reference.name == helper.name
        && reference.descriptor == helper.descriptor
}

pub fn array_helper_has_direct_use(
    helper: &RawMethodReference,
    scans: &[ArrayHelperUseScan],
) -> bool {
    scans.iter().any(|scan| {
        scan.direct_calls
            .iter()
            .map(|call| &call.target)
            .chain(&scan.ldc_handles)
            .any(|reference| same_raw_target(reference, helper))
    })
}

pub(crate) fn array_helper_census_refusal(
    helper: &ClassSourceArrayConstructorCandidate,
    candidates: &[ClassSourceArrayConstructorCandidate],
    scans: &[ArrayHelperUseScan],
    budget: &mut Budget,
) -> Result<Option<String>> {
    if candidates.is_empty() || scans.is_empty() {
        return Ok(Some("the same-run class use census is absent".to_owned()));
    }
    let Some(first) = scans.first() else {
        return Ok(Some("the same-run class use census is absent".to_owned()));
    };
    let setup_cost = u64::try_from(scans.len())
        .unwrap_or(u64::MAX)
        .saturating_add(u64::try_from(first.bootstrap_rows.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(candidates.len()).unwrap_or(u64::MAX));
    budget.charge(CountedBudgetDimension::IrItems, setup_cost)?;
    let row_count = u64::try_from(first.bootstrap_rows.len()).unwrap_or(u64::MAX);
    let argument_count = first.bootstrap_rows.iter().fold(0_u64, |sum, row| {
        sum.saturating_add(u64::try_from(row.arguments.len()).unwrap_or(u64::MAX))
    });
    let scan_count = u64::try_from(scans.len()).unwrap_or(u64::MAX);
    let reference_count = scans.iter().fold(0_u64, |sum, scan| {
        sum.saturating_add(u64::try_from(scan.direct_calls.len()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(scan.ldc_handles.len()).unwrap_or(u64::MAX))
    });
    let indy_count = scans.iter().fold(0_u64, |sum, scan| {
        sum.saturating_add(u64::try_from(scan.invokedynamic_sites.len()).unwrap_or(u64::MAX))
    });
    let dynamic_count = scans.iter().fold(0_u64, |sum, scan| {
        sum.saturating_add(u64::try_from(scan.dynamic_bootstrap_indices.len()).unwrap_or(u64::MAX))
    });
    let candidate_site_count = candidates.iter().fold(0_u64, |sum, candidate| {
        sum.saturating_add(u64::try_from(candidate.sites.len()).unwrap_or(u64::MAX))
    });
    let candidate_count = u64::try_from(candidates.len()).unwrap_or(u64::MAX);
    let work = row_count
        .saturating_mul(row_count)
        .saturating_mul(2)
        .saturating_add(argument_count)
        .saturating_add(reference_count)
        .saturating_add(scan_count.saturating_mul(row_count.saturating_add(argument_count)))
        .saturating_add(indy_count)
        .saturating_add(dynamic_count)
        .saturating_add(
            candidate_site_count.saturating_mul(
                scan_count
                    .saturating_add(indy_count)
                    .saturating_add(row_count)
                    .saturating_add(1),
            ),
        )
        .saturating_add(
            argument_count
                .saturating_mul(scan_count)
                .saturating_mul(indy_count)
                .saturating_mul(candidate_site_count.saturating_add(1)),
        )
        .saturating_add(argument_count.saturating_mul(candidate_count))
        .saturating_add(candidate_count);
    budget.charge(CountedBudgetDimension::IrItems, work)?;

    let helper_target = RawMethodReference {
        owner: helper.helper_owner.clone(),
        name: helper.helper.name.clone(),
        descriptor: helper.helper.descriptor.clone(),
    };
    for scan in scans {
        budget.poll()?;
        if !scan.complete || scan.member.is_none() {
            return Ok(Some(
                "at least one same-run method Code/use scan is incomplete".to_owned(),
            ));
        }
        if array_helper_has_direct_use(&helper_target, std::slice::from_ref(scan)) {
            return Ok(Some(
                "the helper has a direct invocation or ldc MethodHandle use".to_owned(),
            ));
        }
    }
    for scan in scans {
        budget.poll()?;
        if !scan.bootstrap_rows.is_empty() && scan.bootstrap_rows != first.bootstrap_rows {
            return Ok(Some(
                "same-run method payloads disagree about the class bootstrap table".to_owned(),
            ));
        }
    }

    let mut reachable = BTreeSet::new();
    for scan in scans {
        budget.poll()?;
        for (_, _, bootstrap_index) in &scan.invokedynamic_sites {
            budget.poll()?;
            reachable.insert(*bootstrap_index);
        }
        reachable.extend(scan.dynamic_bootstrap_indices.iter().copied());
    }
    let mut queue = reachable.iter().copied().collect::<VecDeque<_>>();
    while let Some(index) = queue.pop_front() {
        budget.poll()?;
        if let Some(row) = first.bootstrap_rows.iter().find(|row| row.index == index) {
            for argument in &row.arguments {
                budget.poll()?;
                if let ArrayBootstrapArgument::Dynamic { bootstrap_index } = argument
                    && reachable.insert(*bootstrap_index)
                {
                    queue.push_back(*bootstrap_index);
                }
            }
        }
    }
    if reachable
        .iter()
        .any(|index| !first.bootstrap_rows.iter().any(|row| row.index == *index))
    {
        return Ok(Some(
            "a reachable dynamic site names a missing bootstrap row".to_owned(),
        ));
    }

    let mut accepted = Vec::new();
    for candidate in candidates {
        budget.poll()?;
        if candidate.helper != helper.helper || candidate.helper_owner != helper.helper_owner {
            return Ok(Some(
                "the grouped sites do not name one exact physical helper".to_owned(),
            ));
        }
        for site in &candidate.sites {
            budget.poll()?;
            let Some(scan) = scans
                .iter()
                .find(|scan| scan.member.as_ref() == Some(&candidate.member))
            else {
                return Ok(Some(
                    "a projected site has no complete same-run method scan".to_owned(),
                ));
            };
            if !scan.invokedynamic_sites.contains(&(
                site.use_site,
                site.site_cp,
                candidate.bootstrap_index,
            )) {
                return Ok(Some(
                    "a projected site does not match its exact BCI/CP/bootstrap tuple".to_owned(),
                ));
            }
            let Some(row) = first
                .bootstrap_rows
                .iter()
                .find(|row| row.index == candidate.bootstrap_index)
            else {
                return Ok(Some("a projected site has no bootstrap row".to_owned()));
            };
            if !matches!(
                row.arguments.get(1),
                Some(ArrayBootstrapArgument::MethodHandle { cp_index, target })
                    if *cp_index == candidate.implementation_index
                        && same_raw_method(target, helper)
            ) {
                return Ok(Some(
                    "the exact bootstrap implementation argument does not name the helper"
                        .to_owned(),
                ));
            }
            accepted.push((
                candidate.member.clone(),
                site.use_site,
                site.site_cp,
                candidate.bootstrap_index,
                candidate.implementation_index,
            ));
        }
    }

    for bootstrap_index in &reachable {
        budget.poll()?;
        let Some(row) = first
            .bootstrap_rows
            .iter()
            .find(|row| row.index == *bootstrap_index)
        else {
            return Ok(Some("a reachable bootstrap row is absent".to_owned()));
        };
        if row
            .bootstrap
            .as_ref()
            .is_some_and(|reference| same_raw_method(reference, helper))
        {
            return Ok(Some(
                "a reachable bootstrap method handle names the helper".to_owned(),
            ));
        }
        for (argument_index, argument) in row.arguments.iter().enumerate() {
            budget.poll()?;
            if let ArrayBootstrapArgument::MethodHandle { cp_index, target } = argument
                && same_raw_method(target, helper)
            {
                if argument_index != 1
                    || !candidates.iter().any(|candidate| {
                        candidate.bootstrap_index == *bootstrap_index
                            && candidate.implementation_index == *cp_index
                    })
                {
                    return Ok(Some(
                        "a reachable bootstrap row has an additional helper handle use".to_owned(),
                    ));
                }
                for scan in scans {
                    budget.poll()?;
                    for (bci, site_cp, site_bootstrap) in &scan.invokedynamic_sites {
                        budget.poll()?;
                        let Some(member) = scan.member.clone() else {
                            return Ok(Some("a method scan has no physical identity".to_owned()));
                        };
                        if site_bootstrap == bootstrap_index
                            && !accepted.contains(&(
                                member,
                                *bci,
                                *site_cp,
                                *site_bootstrap,
                                *cp_index,
                            ))
                        {
                            return Ok(Some(
                                "a bootstrap row also serves an unprojected invokedynamic site"
                                    .to_owned(),
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(None)
}

#[derive(Clone)]
pub struct LambdaHelperUseSite {
    pub member: PhysicalMethodId,
    pub helper: RawMethodReference,
    pub bootstrap_index: u16,
    pub implementation_index: u16,
    pub use_site: u32,
    pub site_cp: u16,
}

/// Whether another staged companion is already declared under `alias`: an alias must not merge two
/// distinct physical names into one source family. Each staged item is the alias it took and the
/// physical companion it retains.
pub fn staged_companion_alias_taken<'a>(
    mut staged: impl Iterator<Item = (&'a str, &'a PhysicalMethodId)>,
    helper: &PhysicalMethodId,
    alias: &str,
) -> bool {
    staged.any(|(taken, retained)| taken == alias && retained.name != helper.name)
}

pub fn lambda_helper_census_refusal(
    candidates: &[LambdaHelperUseSite],
    scans: &[ArrayHelperUseScan],
    budget: &mut Budget,
) -> Result<Option<String>> {
    let Some(first) = scans.first() else {
        return Ok(Some("same-run class use census is absent".to_owned()));
    };
    let Some(candidate) = candidates.first() else {
        return Ok(Some("no owned use site".to_owned()));
    };
    let target = candidate.helper.clone();
    let row_count = u64::try_from(first.bootstrap_rows.len()).unwrap_or(u64::MAX);
    let scan_count = u64::try_from(scans.len()).unwrap_or(u64::MAX);
    let candidate_count = u64::try_from(candidates.len()).unwrap_or(u64::MAX);
    let argument_count = first.bootstrap_rows.iter().fold(0_u64, |sum, row| {
        sum.saturating_add(u64::try_from(row.arguments.len()).unwrap_or(u64::MAX))
    });
    let tuple_count = scans.iter().fold(0_u64, |sum, scan| {
        sum.saturating_add(u64::try_from(scan.invokedynamic_sites.len()).unwrap_or(u64::MAX))
    });
    let reference_count = scans.iter().fold(0_u64, |sum, scan| {
        sum.saturating_add(u64::try_from(scan.direct_calls.len()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(scan.ldc_handles.len()).unwrap_or(u64::MAX))
    });
    let work = row_count
        .saturating_mul(row_count)
        .saturating_mul(2)
        .saturating_add(argument_count)
        .saturating_add(reference_count)
        .saturating_add(scan_count.saturating_mul(row_count.saturating_add(argument_count)))
        .saturating_add(tuple_count)
        .saturating_add(
            candidate_count.saturating_mul(
                scan_count
                    .saturating_add(tuple_count)
                    .saturating_add(row_count)
                    .saturating_add(argument_count)
                    .saturating_add(1),
            ),
        )
        .saturating_add(
            argument_count.saturating_mul(scan_count).saturating_mul(
                tuple_count
                    .saturating_add(candidate_count)
                    .saturating_add(1),
            ),
        );
    budget.charge(CountedBudgetDimension::IrItems, work)?;
    for scan in scans {
        budget.poll()?;
        if !scan.complete || scan.member.is_none() {
            return Ok(Some("an all-class Code/use scan is incomplete".to_owned()));
        }
        if array_helper_has_direct_use(&target, std::slice::from_ref(scan)) {
            return Ok(Some(
                "helper has a direct invocation or ldc MethodHandle use".to_owned(),
            ));
        }
        if !scan.bootstrap_rows.is_empty() && scan.bootstrap_rows != first.bootstrap_rows {
            return Ok(Some(
                "same-run payloads disagree about BootstrapMethods".to_owned(),
            ));
        }
    }
    for owned in candidates {
        budget.poll()?;
        let Some(scan) = scans
            .iter()
            .find(|scan| scan.member.as_ref() == Some(&owned.member))
        else {
            return Ok(Some("owned site has no all-class use scan".to_owned()));
        };
        if !scan.invokedynamic_sites.contains(&(
            owned.use_site,
            owned.site_cp,
            owned.bootstrap_index,
        )) {
            return Ok(Some(
                "owned site does not match exact BCI/CP/bootstrap tuple".to_owned(),
            ));
        }
        let Some(row) = first
            .bootstrap_rows
            .iter()
            .find(|row| row.index == owned.bootstrap_index)
        else {
            return Ok(Some("owned site has no bootstrap row".to_owned()));
        };
        if owned.helper != target
            || !matches!(row.arguments.get(1), Some(ArrayBootstrapArgument::MethodHandle { cp_index, target: actual }) if *cp_index == owned.implementation_index && same_raw_target(actual, &target))
        {
            return Ok(Some(
                "exact LambdaMetafactory implementation handle differs".to_owned(),
            ));
        }
    }
    let mut reachable = BTreeSet::new();
    let mut dynamic_reachable = BTreeSet::new();
    for scan in scans {
        for (_, _, index) in &scan.invokedynamic_sites {
            reachable.insert(*index);
        }
        reachable.extend(scan.dynamic_bootstrap_indices.iter().copied());
        dynamic_reachable.extend(scan.dynamic_bootstrap_indices.iter().copied());
    }
    let mut queue = reachable.iter().copied().collect::<VecDeque<_>>();
    while let Some(index) = queue.pop_front() {
        budget.poll()?;
        let Some(row) = first.bootstrap_rows.iter().find(|row| row.index == index) else {
            return Ok(Some("reachable bootstrap row is missing".to_owned()));
        };
        for argument in &row.arguments {
            budget.poll()?;
            if let ArrayBootstrapArgument::Dynamic { bootstrap_index } = argument {
                dynamic_reachable.insert(*bootstrap_index);
                if reachable.insert(*bootstrap_index) {
                    queue.push_back(*bootstrap_index);
                }
            }
        }
    }
    let mut reachable_sites = Vec::new();
    for scan in scans {
        for site in &scan.invokedynamic_sites {
            budget.poll()?;
            if reachable.contains(&site.2) {
                reachable_sites.push((scan.member.clone(), site.0, site.1, site.2));
            }
        }
    }
    for index in &reachable {
        budget.poll()?;
        let Some(row) = first.bootstrap_rows.iter().find(|row| row.index == *index) else {
            return Ok(Some("reachable bootstrap row is missing".to_owned()));
        };
        if row
            .bootstrap
            .as_ref()
            .is_some_and(|reference| same_raw_target(reference, &target))
        {
            return Ok(Some(
                "helper occurs as a reachable bootstrap method".to_owned(),
            ));
        }
        for (argument_index, argument) in row.arguments.iter().enumerate() {
            budget.poll()?;
            if let ArrayBootstrapArgument::MethodHandle {
                cp_index,
                target: actual,
            } = argument
                && same_raw_target(actual, &target)
            {
                if dynamic_reachable.contains(index) {
                    return Ok(Some(
                        "helper-bearing bootstrap row is also reachable through CONSTANT_Dynamic"
                            .to_owned(),
                    ));
                }
                if argument_index != 1
                    || !candidates.iter().any(|candidate| {
                        candidate.bootstrap_index == *index
                            && candidate.implementation_index == *cp_index
                    })
                {
                    return Ok(Some(
                        "reachable bootstrap contains an additional helper handle use".to_owned(),
                    ));
                }
                if !reachable_sites.iter().any(|site| site.3 == *index) {
                    return Ok(Some(
                        "reachable helper bootstrap has no owned invokedynamic site".to_owned(),
                    ));
                }
                for (member, bci, cp, bootstrap) in
                    reachable_sites.iter().filter(|site| site.3 == *index)
                {
                    if !candidates.iter().any(|candidate| {
                        Some(&candidate.member) == member.as_ref()
                            && candidate.use_site == *bci
                            && candidate.site_cp == *cp
                            && candidate.bootstrap_index == *bootstrap
                            && candidate.implementation_index == *cp_index
                    }) {
                        return Ok(Some(
                            "a reachable helper bootstrap serves an unprojected invokedynamic site"
                                .to_owned(),
                        ));
                    }
                }
            }
        }
    }
    Ok(None)
}

pub fn lambda_helper_refusal_diagnostic(
    helper: &str,
    use_site: Option<u32>,
    reason: &str,
    provenance: Option<Provenance>,
) -> Diagnostic {
    Diagnostic {
        code: "lambda_helper_projection_refused".to_owned(),
        severity: DiagnosticSeverity::Warning,
        message: format!(
            "physical helper {helper:?} at invokedynamic {use_site:?} was retained: {reason}"
        ),
        provenance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalVariant, SnapshotId,
    };

    fn method(name: &[u8]) -> PhysicalMethodId {
        PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("lambda-hide".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("00".repeat(32)),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(b"()I".to_vec()),
        }
    }

    fn invoke(caller: &PhysicalMethodId, bci: u32, name: &[u8]) -> SameClassInvokeUse {
        invoke_owned(caller, bci, b"p/S", name)
    }

    fn invoke_owned(
        caller: &PhysicalMethodId,
        bci: u32,
        owner: &[u8],
        name: &[u8],
    ) -> SameClassInvokeUse {
        SameClassInvokeUse {
            caller: format!("{}@{}", String::from_utf8_lossy(&caller.name.0), bci),
            physical_caller: caller.clone(),
            bci,
            opcode: 0xb8,
            owner: owner.to_vec(),
            name: name.to_vec(),
            descriptor: b"()I".to_vec(),
            argument_values: Vec::new(),
            receiver_value: None,
            result_value: None,
            argument_value_facts: Vec::new(),
            receiver_value_fact: None,
            result_value_fact: None,
            ssa_operands_complete: false,
            constructor_receiver: None,
        }
    }

    fn scan(member: &PhysicalMethodId, invokes: Vec<SameClassInvokeUse>) -> MemberUseScan {
        MemberUseScan {
            complete: true,
            member: Some(member.clone()),
            invokes,
            ..MemberUseScan::default()
        }
    }

    #[test]
    fn complete_scan_with_only_allowed_calls_may_hide_all_channels() {
        let caller = method(b"run");
        let helper = method(b"lambda$run$0");
        let scans = [scan(
            &caller,
            vec![
                invoke(&caller, 4, b"lambda$run$0"),
                invoke_owned(&caller, 12, b"q/Other", b"lambda$run$0"),
                invoke(&caller, 9, b"other"),
            ],
        )];
        let allowed = [(caller.clone(), 4)];
        assert!(lambda_companion_may_hide(&scans, b"p/S", &helper, &allowed));
        assert!(access_bridge_may_hide(&scans, b"p/S", &helper, &allowed));
        assert!(array_helper_may_omit(&scans, b"p/S", &helper, &allowed));
    }

    #[test]
    fn extra_call_or_incomplete_or_empty_scan_blocks_hiding() {
        let caller = method(b"run");
        let helper = method(b"lambda$run$0");
        let allowed = [(caller.clone(), 4)];
        assert!(!lambda_companion_may_hide(&[], b"p/S", &helper, &[]));
        assert!(!access_bridge_may_hide(&[], b"p/S", &helper, &[]));
        assert!(!array_helper_may_omit(&[], b"p/S", &helper, &[]));
        assert!(!covariant_bridge_may_hide(&[], b"p/S", &helper));

        let extra = [scan(
            &caller,
            vec![
                invoke(&caller, 4, b"lambda$run$0"),
                invoke(&caller, 12, b"lambda$run$0"),
            ],
        )];
        assert!(!lambda_companion_may_hide(
            &extra, b"p/S", &helper, &allowed
        ));
        assert!(!access_bridge_may_hide(&extra, b"p/S", &helper, &allowed));
        assert!(!array_helper_may_omit(&extra, b"p/S", &helper, &allowed));

        let mut incomplete = [scan(&caller, vec![invoke(&caller, 4, b"lambda$run$0")])];
        incomplete[0].complete = false;
        assert!(!lambda_companion_may_hide(
            &incomplete,
            b"p/S",
            &helper,
            &allowed
        ));
        assert!(!covariant_bridge_may_hide(&incomplete, b"p/S", &helper));
        incomplete[0].complete = true;
        incomplete[0].member = None;
        assert!(!access_bridge_may_hide(
            &incomplete,
            b"p/S",
            &helper,
            &allowed
        ));
    }

    #[test]
    fn ldc_method_handle_reference_blocks_synthetic_hiding() {
        let caller = method(b"run");
        let target = method(b"access$0");
        let mut s = scan(&caller, Vec::new());
        s.bootstrap_captured = true;
        s.member_refs.push(SameClassMemberRef {
            owner: b"p/S".to_vec(),
            name: b"access$0".to_vec(),
            descriptor: b"()I".to_vec(),
            method: true,
            source: MemberRefSource::LdcMethodHandle,
        });
        assert!(!access_bridge_may_hide(&[s.clone()], b"p/S", &target, &[]));
        assert!(!covariant_bridge_may_hide(&[s.clone()], b"p/S", &target));
        assert!(!lambda_companion_may_hide(
            &[s.clone()],
            b"p/S",
            &target,
            &[]
        ));
        assert!(!array_helper_may_omit(&[s], b"p/S", &target, &[]));
    }

    #[test]
    fn bootstrap_method_handle_blocks_bridges_but_allows_lambda_and_array_census() {
        let caller = method(b"run");
        let target = method(b"synthetic$0");
        let mut s = scan(&caller, Vec::new());
        s.bootstrap_captured = true;
        s.member_refs.push(SameClassMemberRef {
            owner: b"p/S".to_vec(),
            name: b"synthetic$0".to_vec(),
            descriptor: b"()I".to_vec(),
            method: true,
            source: MemberRefSource::BootstrapMethod,
        });
        assert!(!access_bridge_may_hide(&[s.clone()], b"p/S", &target, &[]));
        assert!(!covariant_bridge_may_hide(&[s.clone()], b"p/S", &target));
        assert!(lambda_companion_may_hide(
            &[s.clone()],
            b"p/S",
            &target,
            &[]
        ));
        assert!(array_helper_may_omit(&[s], b"p/S", &target, &[]));
    }

    #[test]
    fn environment_is_closed_jar_enforces_single_closed_domain() {
        use jarde_reader::view::{
            DelegationPolicy, LayoutMode, LoadDomain, ModuleMode, PhysicalView, RuntimeProfile,
            RuntimeView,
        };

        let snapshot = SnapshotId("jar-1".to_owned());
        let base_domain = LoadDomain {
            loader: LoaderId("app".into()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::Container {
                origin: ContainerOrigin {
                    snapshot: snapshot.clone(),
                    root_container: ContainerId(ROOT_CONTAINER.to_owned()),
                    steps: Vec::new(),
                },
                prefix: ArchiveNameBytes(Vec::new()),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let closed = ResolutionEnvironment {
            domains: vec![base_domain.clone()],
            providers: Vec::new(),
            runtime: RuntimeView {
                physical: PhysicalView {
                    snapshot: snapshot.clone(),
                    scope: PhysicalScope::SnapshotAll,
                },
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                load_domain: base_domain.clone(),
            },
        };
        assert!(environment_is_closed_jar(1, &closed));
        assert!(!environment_is_closed_jar(2, &closed));

        let mut multi_release = closed.clone();
        multi_release.runtime.profile.multi_release = MultiReleasePolicy::Enabled;
        assert!(!environment_is_closed_jar(1, &multi_release));

        let mut external_override = closed.clone();
        external_override.runtime.load_domain.external_override = RuntimeUncertainty::Unknown;
        assert!(!environment_is_closed_jar(1, &external_override));

        let mut runtime_transformed = closed.clone();
        runtime_transformed
            .runtime
            .load_domain
            .runtime_transformation = RuntimeUncertainty::Unknown;
        assert!(!environment_is_closed_jar(1, &runtime_transformed));

        let mut with_parent = closed.clone();
        with_parent.runtime.load_domain.parent_loader = Some(LoaderId("boot".into()));
        assert!(!environment_is_closed_jar(1, &with_parent));

        let mut standalone = closed.clone();
        standalone.runtime.load_domain.roots = vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.clone(),
        }];
        assert!(!environment_is_closed_jar(1, &standalone));

        let mut nested_scope = closed.clone();
        nested_scope.runtime.physical.scope = PhysicalScope::ArtifactTree {
            root_container: ContainerId("nested.jar".to_owned()),
        };
        assert!(!environment_is_closed_jar(1, &nested_scope));
    }

    #[test]
    fn covariant_bridge_allows_forward_to_other_descriptor_only() {
        let bridge = method(b"get");
        let mut forward = invoke(&bridge, 1, b"get");
        forward.descriptor = b"()Ljava/lang/String;".to_vec();
        let scans = [scan(&bridge, vec![forward, invoke(&bridge, 9, b"other")])];
        assert!(covariant_bridge_may_hide(&scans, b"p/S", &bridge));

        let caller = method(b"run");
        let direct = [scan(&caller, vec![invoke(&caller, 4, b"get")])];
        assert!(!covariant_bridge_may_hide(&direct, b"p/S", &bridge));
    }

    #[test]
    fn referenced_classes_distinguish_se8_platform_from_third_party_javax_and_missing() {
        assert!(referenced_classes_are_present(
            &[
                b"java/lang/String".as_slice(),
                b"org/w3c/dom/Node".as_slice(),
                b"org/xml/sax/SAXException".as_slice(),
                b"javax/crypto/Cipher".as_slice(),
                b"[I".as_slice(),
            ],
            &[] as &[&[u8]],
        ));
        assert!(
            !referenced_classes_are_present(
                &[b"javax/servlet/http/HttpServlet".as_slice()],
                &[] as &[&[u8]],
            ),
            "third-party javax/servlet must not be treated as a JDK 8 platform class"
        );
        assert!(!referenced_classes_are_present(
            &[b"com/missing/Type".as_slice()],
            &[] as &[&[u8]],
        ));
        assert!(referenced_classes_are_present(
            &[b"com/missing/Type".as_slice()],
            &[b"com/missing/Type".as_slice()],
        ));
        assert!(!referenced_classes_are_present(
            &[b"[Lcom/missing/Type;".as_slice()],
            &[] as &[&[u8]],
        ));

        let mut referenced = vec![0xed, 0xa0, 0x81, 0xed, 0xb0, 0x80];
        referenced.extend_from_slice(b"Subject");
        let mut present = vec![0xf0, 0x90, 0x90, 0x80];
        present.extend_from_slice(b"Subject");
        assert!(referenced_classes_are_present(
            &[referenced.as_slice()],
            &[present.as_slice()],
        ));

        let extracted = collect_referenced_class_names(
            &[],
            &[b"Ljavax/servlet/Filter;", b"[I"],
            &[b"([Lcom/missing/Arg;)Lcom/missing/Ret;"],
        )
        .expect("valid descriptors parse");
        assert_eq!(
            extracted,
            vec![
                b"javax/servlet/Filter".to_vec(),
                b"com/missing/Arg".to_vec(),
                b"com/missing/Ret".to_vec(),
            ]
        );
        assert!(collect_referenced_class_names(&[], &[b"Lbad"], &[]).is_none());
    }

    #[test]
    fn collect_bridge_referenced_class_names_scopes_to_bridge_types_and_fails_closed() {
        let extracted = collect_bridge_referenced_class_names(
            b"(Ljava/lang/Object;)Ljava/lang/Object;",
            b"(Ljavax/servlet/Filter;)[Lcom/example/Item;",
            &[b"javax/servlet/Filter"],
            &[b"javax/servlet/ServletException"],
            &[b"p/Base", b"p/GrandBase"],
        )
        .expect("valid bridge descriptors parse");
        assert_eq!(
            extracted,
            vec![
                b"java/lang/Object".to_vec(),
                b"java/lang/Object".to_vec(),
                b"javax/servlet/Filter".to_vec(),
                b"com/example/Item".to_vec(),
                b"javax/servlet/Filter".to_vec(),
                b"javax/servlet/ServletException".to_vec(),
                b"p/Base".to_vec(),
                b"p/GrandBase".to_vec(),
            ]
        );
        assert!(
            !referenced_classes_are_present(
                &extracted,
                &[
                    b"p/Base".as_slice(),
                    b"p/GrandBase".as_slice(),
                    b"com/example/Item".as_slice(),
                ],
            ),
            "missing javax/servlet types referenced by the bridge must block closure"
        );
        assert!(
            referenced_classes_are_present(
                &extracted,
                &[
                    b"p/Base".as_slice(),
                    b"p/GrandBase".as_slice(),
                    b"com/example/Item".as_slice(),
                    b"javax/servlet/Filter".as_slice(),
                    b"javax/servlet/ServletException".as_slice(),
                ],
            ),
            "present bridge types close cleanly"
        );
        assert!(
            collect_bridge_referenced_class_names(b"(Lbad)V", b"()V", &[], &[], &[]).is_none(),
            "malformed bridge descriptor must fail closed"
        );
        assert!(
            collect_bridge_referenced_class_names(b"()V", b"()Lbad", &[], &[], &[]).is_none(),
            "malformed target descriptor must fail closed"
        );
    }

    fn raw_ref(owner: &[u8], name: &[u8], descriptor: &[u8]) -> RawMethodReference {
        RawMethodReference {
            owner: JvmBytes(owner.to_vec()),
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        }
    }

    fn lambda_id(name: &[u8]) -> PhysicalMethodId {
        PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("lambda-census".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("00".repeat(32)),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(b"()Ljava/util/function/IntSupplier;".to_vec()),
        }
    }

    fn lambda_target() -> RawMethodReference {
        raw_ref(b"p/S", b"lambda$x$0", b"()I")
    }

    fn lambda_candidate(member: PhysicalMethodId) -> LambdaHelperUseSite {
        LambdaHelperUseSite {
            member,
            helper: lambda_target(),
            bootstrap_index: 0,
            implementation_index: 21,
            use_site: 4,
            site_cp: 17,
        }
    }

    fn lambda_method_handle(cp_index: u16) -> ArrayBootstrapArgument {
        ArrayBootstrapArgument::MethodHandle {
            cp_index,
            target: lambda_target(),
        }
    }

    fn lambda_scan(
        member: PhysicalMethodId,
        rows: Vec<ArrayBootstrapRow>,
        sites: Vec<(u32, u16, u16)>,
    ) -> ArrayHelperUseScan {
        ArrayHelperUseScan {
            complete: true,
            member: Some(member),
            direct_calls: Vec::new(),
            ldc_handles: Vec::new(),
            bootstrap_rows: rows,
            invokedynamic_sites: sites,
            dynamic_bootstrap_indices: Vec::new(),
        }
    }

    fn lambda_row(index: u16, arguments: Vec<ArrayBootstrapArgument>) -> ArrayBootstrapRow {
        ArrayBootstrapRow {
            index,
            bootstrap: None,
            arguments,
        }
    }

    fn census_budget() -> Budget {
        use jarde_reader::budget::Limits;
        Budget::new(Limits {
            input_bytes: u64::MAX,
            archive_entries: u64::MAX,
            entry_bytes: u64::MAX,
            read_bytes: u64::MAX,
            class_bytes: u64::MAX,
            attribute_bytes: u64::MAX,
            code_bytes: u64::MAX,
            result_items: u64::MAX,
            output_bytes: u64::MAX,
            class_headers: u64::MAX,
            method_bodies: u64::MAX,
            ir_items: u64::MAX,
            ir_edges: u64::MAX,
            analysis_steps: u64::MAX,
            normalization_clones: u64::MAX,
            nested_depth: u64::MAX,
            dependency_depth: u64::MAX,
            elapsed_millis: u64::MAX,
        })
    }

    #[test]
    fn direct_invocation_and_ldc_handle_refuse_the_exact_physical_helper() {
        let helper = raw_ref(b"p/Subject", b"lambda$arrayCtor$0", b"(I)[I");
        let mut scan = ArrayHelperUseScan::default();
        scan.direct_calls.push(RawMethodCall {
            bci: 4,
            opcode: 0xb8,
            interface: false,
            target: helper.clone(),
        });
        assert!(array_helper_has_direct_use(
            &helper,
            std::slice::from_ref(&scan)
        ));

        scan.direct_calls.clear();
        scan.ldc_handles.push(helper.clone());
        assert!(array_helper_has_direct_use(
            &helper,
            std::slice::from_ref(&scan)
        ));

        scan.ldc_handles[0].descriptor = JvmBytes(b"(J)[I".to_vec());
        assert!(!array_helper_has_direct_use(
            &helper,
            std::slice::from_ref(&scan)
        ));
    }

    #[test]
    fn shared_bootstrap_row_rejects_any_unprojected_invokedynamic_site() {
        let member = lambda_id(b"make");
        let candidate = lambda_candidate(member.clone());
        let rows = vec![lambda_row(
            0,
            vec![ArrayBootstrapArgument::Other, lambda_method_handle(21)],
        )];
        let scans = vec![lambda_scan(
            member.clone(),
            rows,
            vec![(4, 17, 0), (9, 18, 0)],
        )];
        assert!(
            lambda_helper_census_refusal(&[candidate], &scans, &mut census_budget())
                .unwrap()
                .unwrap()
                .contains("unprojected invokedynamic")
        );
    }

    #[test]
    fn nested_dynamic_bootstrap_with_helper_in_non_implementation_argument_is_rejected() {
        let member = lambda_id(b"make");
        let candidate = lambda_candidate(member.clone());
        let rows = vec![
            lambda_row(
                0,
                vec![
                    ArrayBootstrapArgument::Other,
                    lambda_method_handle(21),
                    ArrayBootstrapArgument::Dynamic { bootstrap_index: 1 },
                ],
            ),
            lambda_row(1, vec![lambda_method_handle(21)]),
        ];
        let scans = vec![lambda_scan(member, rows, vec![(4, 17, 0)])];
        assert!(
            lambda_helper_census_refusal(&[candidate], &scans, &mut census_budget())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn direct_helper_invocation_and_incomplete_scan_both_refuse() {
        let member = lambda_id(b"make");
        let candidate = lambda_candidate(member.clone());
        let rows = vec![lambda_row(
            0,
            vec![ArrayBootstrapArgument::Other, lambda_method_handle(21)],
        )];
        let mut direct_scan = lambda_scan(member.clone(), rows.clone(), vec![(4, 17, 0)]);
        direct_scan.direct_calls.push(RawMethodCall {
            bci: 4,
            opcode: 0xb8,
            interface: false,
            target: lambda_target(),
        });
        assert!(
            lambda_helper_census_refusal(
                std::slice::from_ref(&candidate),
                std::slice::from_ref(&direct_scan),
                &mut census_budget()
            )
            .unwrap()
            .unwrap()
            .contains("direct invocation")
        );

        let mut incomplete = lambda_scan(member, rows, vec![(4, 17, 0)]);
        incomplete.direct_calls.clear();
        incomplete.complete = false;
        assert!(
            lambda_helper_census_refusal(&[candidate], &[incomplete], &mut census_budget())
                .unwrap()
                .unwrap()
                .contains("incomplete")
        );
    }

    #[test]
    fn constant_dynamic_reuse_of_an_owned_lambda_row_refuses_projection() {
        let member = lambda_id(b"make");
        let candidate = lambda_candidate(member.clone());
        let rows = vec![lambda_row(
            0,
            vec![ArrayBootstrapArgument::Other, lambda_method_handle(21)],
        )];
        let mut scan = lambda_scan(member, rows, vec![(4, 17, 0)]);
        scan.dynamic_bootstrap_indices.push(0);
        assert!(
            lambda_helper_census_refusal(&[candidate], &[scan], &mut census_budget())
                .unwrap()
                .unwrap()
                .contains("CONSTANT_Dynamic")
        );
    }

    #[test]
    fn nested_dynamic_back_edge_to_earlier_owned_row_refuses_independent_of_queue_order() {
        let member = lambda_id(b"make");
        let candidate = lambda_candidate(member.clone());
        let rows = vec![
            lambda_row(
                0,
                vec![ArrayBootstrapArgument::Other, lambda_method_handle(21)],
            ),
            lambda_row(
                1,
                vec![ArrayBootstrapArgument::Dynamic { bootstrap_index: 0 }],
            ),
        ];
        let mut scan = lambda_scan(member, rows, vec![(4, 17, 0)]);
        scan.dynamic_bootstrap_indices.push(1);
        assert!(
            lambda_helper_census_refusal(&[candidate], &[scan], &mut census_budget())
                .unwrap()
                .unwrap()
                .contains("CONSTANT_Dynamic")
        );
    }

    #[test]
    fn cancellation_stops_class_census_before_publication() {
        let member = lambda_id(b"make");
        let candidate = lambda_candidate(member.clone());
        let rows = vec![lambda_row(
            0,
            vec![ArrayBootstrapArgument::Other, lambda_method_handle(21)],
        )];
        let scans = vec![lambda_scan(member, rows, vec![(4, 17, 0)])];
        let mut budget = census_budget();
        budget.cancellation_token().cancel();
        assert!(matches!(
            lambda_helper_census_refusal(&[candidate], &scans, &mut budget),
            Err(jarde_reader::error::Error::Cancelled { .. })
        ));
    }

    #[test]
    fn staged_alias_conflict_compares_the_alias_name_not_the_declaration() {
        let first = lambda_id(b"lambda$x$0");
        let second = lambda_id(b"lambda$x$1");
        let alias = "lambda$x$0$jarde";
        let taken = [
            (alias, &first),
            ("    private static int lambda$x$1$jarde(int arg0)", &second),
        ];
        assert!(staged_companion_alias_taken(
            taken.into_iter(),
            &second,
            alias
        ));
        assert!(!staged_companion_alias_taken(
            taken.into_iter(),
            &first,
            alias
        ));
        assert!(!staged_companion_alias_taken(
            [("    private static int lambda$x$1$jarde(int arg0)", &second)].into_iter(),
            &first,
            alias
        ));
    }
}
