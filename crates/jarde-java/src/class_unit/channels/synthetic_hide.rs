//! Whether one synthetic member may leave the class text.

use std::collections::HashSet;

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::AnalysisStage;
use jarde_jvm::resolver::ReadReason;
use jarde_reader::budget::Budget;
use jarde_reader::classfile::{CpEntryFacts, CpEntryKind, DescriptorKind, descriptor_facts};
use jarde_reader::model::{
    ArchiveNameBytes, ContainerId, ContainerOrigin, JvmBytes, PhysicalDefinitionId,
    PhysicalMethodId,
};
use jarde_reader::view::{
    LoadRoot, LoaderId, MultiReleasePolicy, PhysicalScope, RuntimeUncertainty,
};

use crate::generic_source_proof::{
    MemberRefSource, MemberUseScan, SameClassInvokeUse, SameClassMemberRef,
};
use crate::port::RecoveryFactPort;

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
}
