//! Slice 3's hit evidence for the acceptance-domain replacement of the fixed arm-pair matrix:
//! a real `(If, Straight)` arm pair the matrix refused — the inner `if` of one arm meeting the
//! sibling's straight tail at the unclaimed inner join — recovered through the engine path of
//! the same run, reconciled against its own summary account with zero mismatches, with the
//! continuation's physical BCI origins intact, and refused by every class the per-arm contract
//! names (a claimed join, a join outside the frame's scope, a quoted or guarded arm, a loop arm
//! leaving elsewhere, an unaccounted external edge) without leaking one visited claim.
//!
//! The boolean early-return consumer gets its own direct witness here: the compound-void
//! delegation has its Switch2 battery, and this module hits `continue_early_return_arm`'s
//! ordinary `ireturn` path directly — acceptance with exactly the one join claim, and the
//! refusals that put every borrowed claim back.

use super::*;
use jarde_jvm::engine::analyze_method_ir;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, Limits};
use jarde_reader::model::{
    ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId,
    PhysicalVariant,
};
use jarde_reader::view::{
    DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode, MultiReleasePolicy,
    PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
};

fn ample() -> Budget {
    Budget::new(Limits {
        input_bytes: 1 << 20,
        archive_entries: 100,
        entry_bytes: 1 << 20,
        read_bytes: 1 << 20,
        class_bytes: 1 << 20,
        attribute_bytes: 1 << 20,
        code_bytes: 1 << 20,
        result_items: 1 << 20,
        output_bytes: 1 << 20,
        class_headers: 100,
        method_bodies: 100,
        ir_items: 1 << 20,
        ir_edges: 1 << 20,
        analysis_steps: 1 << 20,
        normalization_clones: 1 << 20,
        nested_depth: 32,
        dependency_depth: 32,
        elapsed_millis: u64::MAX,
    })
}

/// Compile one real source with `javac`; the bytes are the recovery input and the test's own
/// auditable provenance, exactly the morph discipline the integration battery follows.
fn compile_class(source: &str, class: &str) -> Vec<u8> {
    let directory = std::env::temp_dir().join(format!(
        "jarde-inner-join-{class}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).expect("the test build directory is created");
    std::fs::write(directory.join(format!("{class}.java")), source)
        .expect("the test source is written");
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(directory.join(format!("{class}.java")))
        .current_dir(&directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = std::fs::read(directory.join(format!("{class}.class")))
        .expect("the compiled class is read");
    let _ = std::fs::remove_dir_all(&directory);
    bytes
}

/// The whole engine drive of one method — canonical, projection, SSA, decode, recovered tree —
/// handed to the check together, all from the same run.
fn with_fresh_recovered(
    source: &str,
    class: &str,
    method: &[u8],
    descriptor: &[u8],
    check: impl FnOnce(
        &CanonicalCfg,
        &NormalFlowView,
        &SsaTable,
        &Operations,
        &MethodCodeFacts,
        &[CpEntryFacts],
        &Recovered,
    ),
) {
    let bytes = compile_class(source, class);
    let mut budget = ample();
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes.clone()), &mut budget)
        .expect("the freshly compiled class opens");
    let owner = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(&bytes).to_hex().to_string()),
            length: u64::try_from(bytes.len()).expect("class length fits"),
        },
        variant: PhysicalVariant::Base,
    };
    let domain = LoadDomain {
        loader: LoaderId("app".to_owned()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let analysis = analyze_method_ir(
        &[snapshot.clone()],
        &MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method: PhysicalMethodId {
                owner,
                name: JvmBytes(method.to_vec()),
                descriptor: JvmBytes(descriptor.to_vec()),
            },
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the freshly compiled method analyzes");
    let ir = analysis.ir();
    let canonical = ir.canonical().expect("canonical CFG exists");
    let ssa = ir.ssa().expect("same-run SSA exists");
    let code = ir.code().expect("decoded method facts exist");
    let operations = Operations::of(code, ir.constant_pool());
    let view =
        NormalFlowView::build(canonical, &mut ample()).expect("the normal-flow projection exists");
    let recovered = recover(
        canonical,
        &view,
        ssa,
        &operations,
        ir.constant_pool(),
        &crate::concat::Plan::empty(),
        &crate::init::Sites::empty(),
        code,
        Some(false),
        false,
        &crate::pass::JAVA_8,
        &mut ample(),
    )
    .expect("the fresh shape recovers");
    check(
        canonical,
        &view,
        ssa,
        &operations,
        code,
        ir.constant_pool(),
        &recovered,
    );
}

fn test_walker<'a>(
    canonical: &'a CanonicalCfg,
    view: &'a NormalFlowView,
    ssa: &'a SsaTable,
    operations: &'a Operations,
    pool: &'a [CpEntryFacts],
    code: &'a MethodCodeFacts,
    chains: &'a crate::concat::Plan,
    sites: &'a crate::init::Sites,
    budget: &'a mut Budget,
    return_is_boolean: bool,
) -> Walker<'a> {
    let excluded_edge_nodes = canonical
        .edges()
        .iter()
        .filter(|edge| {
            matches!(
                edge.kind(),
                CanonicalEdgeKind::Exception { .. } | CanonicalEdgeKind::Call { .. }
            )
        })
        .flat_map(|edge| [edge.from().clone(), edge.to().clone()])
        .collect();
    Walker {
        canonical,
        edge_index: CanonicalEdgeIndex::from_canonical(canonical),
        view,
        ssa,
        operations,
        pool,
        chains,
        sites,
        code,
        method_synchronized: Some(false),
        has_reachable_explicit_monitor: false,
        return_is_boolean,
        handlers: &code.exception_handlers,
        profile: &crate::pass::JAVA_8,
        budget,
        catch_joins: BTreeSet::new(),
        loop_catch_terminal_owners: Vec::new(),
        fragmented: None,
        excluded_edge_nodes,
        visited: BTreeSet::new(),
        unclosed_tail_at: None,
        own_monitor: None,
        depth: 0,
    }
}

/// The first `if` whose then arm is itself an `if` and whose else arm is straight, anywhere in
/// the tree — the pair the fixed matrix refused.
fn find_if_straight_pair<'a>(
    regions: &[&'a Region],
) -> Option<(
    &'a CanonicalBlockId,
    &'a Region,
    &'a Region,
    &'a CanonicalBlockId,
)> {
    for region in regions {
        if let Region::If {
            branch,
            then_arm,
            else_arm,
            join: Some(join),
            ..
        } = region
            && matches!(then_arm.as_ref(), Region::If { .. })
            && matches!(else_arm.as_ref(), Region::Straight { .. })
        {
            return Some((branch, then_arm, else_arm, join));
        }
        if let Some(found) = find_if_straight_pair(&region.composed_children()) {
            return Some(found);
        }
    }
    None
}

/// `(If, Straight)`: the inner `if` of one arm meets the sibling's straight tail at the
/// unclaimed inner join, inside a loop, so the pair continues with a real tail and the loop's
/// own exit beyond it.
const INNER_JOIN_PAIR_SOURCE: &str = r#"
public class InnerJoinArmPair {
    public static int test(int n, int a, int b, int c) {
        int x = 0;
        for (int i = 0; i < n; i++) {
            if (a > 2) {
                if (b > 4) {
                    if (c > 6) {
                        x += 1;
                    } else {
                        x += 2;
                    }
                } else {
                    x += 3;
                }
                x += 5;
            } else {
                x += 4;
            }
            if (x > 90) {
                break;
            }
        }
        return x;
    }

    public static void main(String[] args) {
        System.out.println(test(4, 3, 5, 7));
        System.out.println(test(4, 3, 5, 0));
        System.out.println(test(4, 1, 5, 7));
        System.out.println(test(0, 3, 5, 7));
    }
}
"#;

#[test]
fn non_matrix_if_straight_pair_composes_with_real_origins_and_refuses_without_pollution() {
    with_fresh_recovered(
        INNER_JOIN_PAIR_SOURCE,
        "InnerJoinArmPair",
        b"test",
        b"(IIII)I",
        |canonical, view, ssa, operations, code, pool, recovered| {
            // The pair used to quote: the whole method is presented as Java.
            assert!(recovered.is_structured(), "{:?}", recovered.fallbacks());
            assert!(recovered.fallbacks().is_empty());
            // The recovered tree's own account matches the CFG/SSA of the same run.
            let mismatches = summary::reconcile_method_summaries(
                recovered,
                canonical,
                ssa,
                operations,
                &mut ample(),
            )
            .expect("the reconciliation completes");
            assert!(
                mismatches.is_empty(),
                "zero summary-account mismatches: {mismatches:?}"
            );

            // Physical origins: every origin block is a real canonical block, and every
            // structure transfer names a real instruction of this method's code.
            let real_bcis: BTreeSet<u32> = code
                .instructions
                .iter()
                .map(|instruction| instruction.bci)
                .collect();
            let mut transfer_leaves = Vec::new();
            {
                let top: Vec<&Region> = recovered.regions.iter().collect();
                collect_transfer_origins(&top, &mut transfer_leaves);
            }
            assert!(
                !transfer_leaves.is_empty(),
                "the loop's exits are stated transfers"
            );
            for source_bci in &transfer_leaves {
                assert!(
                    real_bcis.contains(source_bci),
                    "transfer source {source_bci} is a real instruction BCI"
                );
            }
            for block in recovered.regions.iter().flat_map(Region::blocks) {
                assert!(
                    canonical.blocks().iter().any(|entry| entry.id() == block),
                    "origin block at {} is a physical canonical block",
                    block.bci()
                );
            }

            // The pair itself, and a direct hit of the per-arm contract on the real join.
            let (branch, then_arm, else_arm, inner_join) = {
                let top: Vec<&Region> = recovered.regions.iter().collect();
                find_if_straight_pair(&top)
                    .expect("the (If, Straight) arm pair exists in the recovered tree")
            };
            let chains = crate::concat::Plan::empty();
            let sites = crate::init::Sites::empty();
            let arm_frame = Frame::default();
            let mut walker_budget = ample();
            let mut walker = test_walker(
                canonical,
                view,
                ssa,
                operations,
                pool,
                code,
                &chains,
                &sites,
                &mut walker_budget,
                false,
            );
            let then_sources = walker
                .arm_join_sources(then_arm, branch, inner_join, &arm_frame)
                .expect("the then arm's sources are bounded")
                .expect("the nested-if arm states its join handover")
                .sources;
            let else_sources = walker
                .arm_join_sources(else_arm, branch, inner_join, &arm_frame)
                .expect("the else arm's sources are bounded")
                .expect("the straight arm states its join handover")
                .sources;
            assert!(!then_sources.is_empty() && !else_sources.is_empty());
            for source in then_sources.iter().chain(else_sources.iter()) {
                assert!(
                    then_arm.blocks().iter().any(|owned| **owned == *source)
                        || else_arm.blocks().iter().any(|owned| **owned == *source),
                    "every source lives inside the arm that contributes it"
                );
            }
            let mut combined = then_sources.clone();
            combined.extend(else_sources);
            let incoming: Vec<(CanonicalEdgeKind, CanonicalBlockId)> = walker
                .incoming(inner_join)
                .filter(|edge| edge.kind() == CanonicalEdgeKind::Normal)
                .map(|edge| (edge.kind(), edge.from().clone()))
                .collect();
            assert!(
                exact_normal_predecessors(&incoming, &combined),
                "the two arms hand over exactly the join's real normal predecessors:\n\
                 incoming {incoming:?} vs sources {combined:?}"
            );

            // The boundary both refusal runs share: the block the tail would reach after the
            // join — a tail that stops short of it has not closed.
            let closing_node = walker
                .outgoing(inner_join)
                .iter()
                .find(|edge| edge.kind() == CanonicalEdgeKind::Normal)
                .map(|edge| edge.to().clone())
                .and_then(|next| view.index_of(&next))
                .expect("the join's own continuation bounds the tail");

            // Refusal 1: the join already belongs to another region — no claim, no run change.
            let join_node = view.index_of(inner_join).expect("the join is projected");
            let mut claimed_budget = ample();
            let mut claimed = test_walker(
                canonical,
                view,
                ssa,
                operations,
                pool,
                code,
                &chains,
                &sites,
                &mut claimed_budget,
                false,
            );
            claimed.visited.insert(join_node);
            let mut pair_run = vec![Region::If {
                prefix: Vec::new(),
                branch: branch.clone(),
                branch_bci: branch.bci(),
                then_arm: Box::new(then_arm.clone()),
                else_arm: Box::new(else_arm.clone()),
                join: Some(inner_join.clone()),
            }];
            let claimed_frame = Frame {
                boundary: Some(closing_node),
                ..Frame::default()
            };
            let before = (claimed.visited.clone(), claimed.unclosed_tail_at);
            assert!(
                !claimed
                    .continue_inner_join_arm(&mut pair_run, Some(inner_join), &claimed_frame)
                    .expect("a claimed join is an ordinary refusal"),
                "a join another region owns is refused"
            );
            assert_eq!(claimed.visited, before.0, "no claim leaks");
            assert_eq!(claimed.unclosed_tail_at, before.1, "no marker leaks");
            assert_eq!(pair_run.len(), 1, "the refused continuation leaves the run");

            // Refusal 2: the join sits outside the frame's scope — the trial claims the tail,
            // sees the exclusion, and puts every claim and the caller's marker back whole.
            let mut short_budget = ample();
            let mut short = test_walker(
                canonical,
                view,
                ssa,
                operations,
                pool,
                code,
                &chains,
                &sites,
                &mut short_budget,
                false,
            );
            short.unclosed_tail_at = Some(branch.bci());
            let excluded: BTreeSet<usize> = canonical
                .blocks()
                .iter()
                .filter_map(|entry| view.index_of(entry.id()))
                .filter(|node| *node != join_node)
                .collect();
            let before = (short.visited.clone(), short.unclosed_tail_at);
            let mut short_run = pair_run.clone();
            let short_frame = Frame {
                scope: Some(excluded),
                boundary: Some(closing_node),
                ..Frame::default()
            };
            assert!(
                !short
                    .continue_inner_join_arm(&mut short_run, Some(inner_join), &short_frame)
                    .expect("an excluded join is an ordinary refusal"),
                "a join outside the frame's scope is refused"
            );
            assert_eq!(short.visited, before.0, "no claim leaks");
            assert_eq!(short.unclosed_tail_at, before.1, "no marker leaks");
            assert_eq!(
                short_run, pair_run,
                "the refused continuation leaves the run"
            );

            // Refusals 3–5 of the per-arm contract: a quoted arm, a loop arm leaving elsewhere,
            // and an arm whose normal edge leaves for a block it neither owns nor hands to the
            // join.
            let fallback_arm = Region::Fallback {
                blocks: vec![branch.clone()],
                reason: FallbackReason::UncoveredBlocks {
                    blocks: vec![branch.bci()],
                },
            };
            assert!(
                walker
                    .arm_join_sources(&fallback_arm, branch, inner_join, &arm_frame)
                    .expect("a quoted arm is a bounded refusal")
                    .is_none(),
                "a quoted arm states no join handover"
            );
            let foreign_exit = canonical
                .blocks()
                .iter()
                .map(|entry| entry.id())
                .find(|id| *id != inner_join && *id != branch)
                .expect("another block exists")
                .clone();
            let stray_loop = Region::Loop {
                header: branch.clone(),
                tests: Vec::new(),
                test_operator: None,
                form: LoopForm::While,
                for_header: None,
                body: vec![Region::Straight {
                    blocks: vec![branch.clone()],
                }],
                exit: Some(foreign_exit),
                gateway_origins: Vec::new(),
            };
            assert!(
                walker
                    .arm_join_sources(&stray_loop, branch, inner_join, &arm_frame)
                    .expect("a loop arm leaving elsewhere is a bounded refusal")
                    .is_none(),
                "a loop arm whose exit is not the join states no handover"
            );
            let unaccounted = walker
                .outgoing(branch)
                .iter()
                .find(|edge| edge.kind() == CanonicalEdgeKind::Normal)
                .map(|edge| edge.to().clone())
                .expect("the branch block has a normal edge");
            let stray_arm = Region::Straight {
                blocks: vec![branch.clone(), unaccounted],
            };
            assert!(
                walker
                    .arm_join_sources(&stray_arm, branch, inner_join, &arm_frame)
                    .expect("an unaccounted leaving edge is a bounded refusal")
                    .is_none(),
                "an arm whose normal edge leaves for a foreign block is refused"
            );
        },
    );
}

/// Every structure transfer the tree states, as the physical instruction origin it names.
fn collect_transfer_origins(regions: &[&Region], out: &mut Vec<u32>) {
    for region in regions {
        if let Some(transfer) = region.transfer_leaf() {
            out.push(transfer.source_bci);
        }
        collect_transfer_origins(&region.composed_children(), out);
    }
}

/// The ordinary boolean `ireturn` consumer: one shared return block, both straight arms its
/// exact normal predecessors — the direct witness the compound-void delegation never gave it.
#[test]
fn continue_early_return_arm_boolean_path_hits_and_refuses_without_pollution() {
    let source = r#"
public class BooleanArmReturn {
    public static boolean pick(int v) {
        boolean flag;
        if (v > 0) {
            flag = true;
        } else {
            flag = false;
        }
        return flag;
    }
}
"#;
    with_fresh_recovered(
        source,
        "BooleanArmReturn",
        b"pick",
        b"(I)Z",
        |canonical, view, ssa, operations, code, pool, _recovered| {
            // The shared physical return block: one `ireturn`, no successors, exactly two
            // normal predecessors, and the branch those arms hang from.
            let (return_block, then_block, else_block, branch_block) = canonical
                .blocks()
                .iter()
                .filter_map(|entry| {
                    let last = ssa.block(entry.id())?.instructions().last()?.clone();
                    (last.opcode() == 0xac)
                        .then(|| {
                            let id = entry.id().clone();
                            let preds: Vec<CanonicalBlockId> = canonical
                                .edges()
                                .iter()
                                .filter(|edge| {
                                    edge.kind() == CanonicalEdgeKind::Normal && edge.to() == &id
                                })
                                .map(|edge| edge.from().clone())
                                .collect();
                            (id, preds)
                        })
                        .filter(|(_, preds)| preds.len() == 2)
                })
                .next()
                .map(|(id, preds)| {
                    let (then_block, else_block) = (preds[0].clone(), preds[1].clone());
                    let branch_block = canonical
                        .edges()
                        .iter()
                        .find(|edge| {
                            edge.kind() == CanonicalEdgeKind::Normal && edge.to() == &then_block
                        })
                        .map(|edge| edge.from().clone())
                        .expect("the then block's predecessor is the branch");
                    (id, then_block, else_block, branch_block)
                })
                .expect("the shared boolean return block exists");
            let return_node = view.index_of(&return_block).expect("return is projected");
            let owners: BTreeSet<usize> =
                [branch_block.clone(), then_block.clone(), else_block.clone()]
                    .into_iter()
                    .map(|block| view.index_of(&block).expect("arm block is projected"))
                    .collect();
            let arm_frame = Frame::default();
            let outer_frame = Frame::default();
            let make_run = || {
                vec![Region::If {
                    prefix: Vec::new(),
                    branch: branch_block.clone(),
                    branch_bci: branch_block.bci(),
                    then_arm: Box::new(Region::Straight {
                        blocks: vec![then_block.clone()],
                    }),
                    else_arm: Box::new(Region::Straight {
                        blocks: vec![else_block.clone()],
                    }),
                    join: Some(return_block.clone()),
                }]
            };
            let chains = crate::concat::Plan::empty();
            let sites = crate::init::Sites::empty();
            let mut accepted_budget = ample();
            let mut walker = test_walker(
                canonical,
                view,
                ssa,
                operations,
                pool,
                code,
                &chains,
                &sites,
                &mut accepted_budget,
                true,
            );
            walker.visited = owners.clone();
            let mut run = make_run();
            assert!(
                walker
                    .continue_early_return_arm(&mut run, &return_block, &arm_frame, &outer_frame)
                    .expect("the boolean return continuation completes"),
                "both straight arms are the shared return's exact normal predecessors"
            );
            assert_eq!(
                walker
                    .visited
                    .difference(&owners)
                    .copied()
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([return_node]),
                "exactly the one return block is claimed"
            );
            let continued_origin = run
                .last()
                .map(|region| region.blocks().into_iter().next_back().cloned())
                .flatten();
            assert_eq!(
                continued_origin,
                Some(return_block.clone()),
                "the return block's physical origin stays with the continuation"
            );

            // The descriptor gate: a walker that does not know the method returns `boolean`
            // refuses the same shape without touching anything.
            let mut untyped_budget = ample();
            let mut untyped = test_walker(
                canonical,
                view,
                ssa,
                operations,
                pool,
                code,
                &chains,
                &sites,
                &mut untyped_budget,
                false,
            );
            untyped.visited = owners.clone();
            let before = untyped.visited.clone();
            let mut untyped_run = make_run();
            assert!(
                !untyped
                    .continue_early_return_arm(
                        &mut untyped_run,
                        &return_block,
                        &arm_frame,
                        &outer_frame,
                    )
                    .expect("the descriptor gate is an ordinary refusal"),
                "a method that does not state a boolean result has no boolean-return continuation"
            );
            assert_eq!(untyped.visited, before, "no claim leaks");
            assert_eq!(untyped_run, make_run(), "the run is untouched");

            // The scope refusal: a return the frame excludes is a trial refusal that puts every
            // borrowed claim — and the caller's own marker — back exactly as it found them.
            let mut scoped_budget = ample();
            let mut scoped = test_walker(
                canonical,
                view,
                ssa,
                operations,
                pool,
                code,
                &chains,
                &sites,
                &mut scoped_budget,
                true,
            );
            scoped.visited = owners.clone();
            scoped.unclosed_tail_at = Some(branch_block.bci());
            let before = (scoped.visited.clone(), scoped.unclosed_tail_at);
            let mut scoped_run = make_run();
            assert!(
                !scoped
                    .continue_early_return_arm(
                        &mut scoped_run,
                        &return_block,
                        &Frame {
                            scope: Some(owners.clone()),
                            ..arm_frame.clone()
                        },
                        &outer_frame,
                    )
                    .expect("an excluded return is a bounded proof refusal"),
                "a return outside the frame's scope is refused"
            );
            assert_eq!(scoped.visited, before.0, "the trial's claim is put back");
            assert_eq!(scoped.unclosed_tail_at, before.1, "the marker is preserved");
            assert_eq!(scoped_run, make_run(), "the run is untouched");
        },
    );
}
