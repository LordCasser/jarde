use super::*;

const DV: &[u8] =
    include_bytes!("../../../../tests/fixtures/java8/loop-body-catch-patrol/javac8/DV.class");
const DF: &[u8] =
    include_bytes!("../../../../tests/fixtures/java8/loop-body-catch-patrol/javac8/DF.class");

pub(super) fn ample_budget() -> Budget {
    Budget::new(jarde_reader::budget::Limits {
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

fn with_frozen_method(
    class_bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    check: impl FnOnce(
        &CanonicalCfg,
        &NormalFlowView,
        &SsaTable,
        &Operations,
        &MethodCodeFacts,
        &Recovered,
        &[CpEntryFacts],
    ),
) {
    with_frozen_method_pool(
        class_bytes,
        method_name,
        descriptor,
        |canonical, view, ssa, operations, code, recovered, pool| {
            assert!(recovered.fallbacks().is_empty(), "{:#?}", recovered.regions);
            assert_eq!(recovered.claimed.len(), canonical.blocks().len());
            check(canonical, view, ssa, operations, code, recovered, pool);
        },
    );
}

pub(super) fn with_frozen_method_ir(
    class_bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    check: impl FnOnce(
        &CanonicalCfg,
        &NormalFlowView,
        &SsaTable,
        &Operations,
        &MethodCodeFacts,
        &Recovered,
    ),
) {
    try_with_frozen_method_ir(
        class_bytes,
        method_name,
        descriptor,
        |canonical, view, ssa, operations, code, recovered| {
            check(canonical, view, ssa, operations, code, recovered);
            Ok(())
        },
    )
    .expect("frozen method drive completes");
}

/// The graceful core of [`with_frozen_method_ir`]: the same drive over the same frozen
/// environment, with every stage's unavailability returned as a reason instead of a panic, and
/// the caller's own check allowed to fail. The sweep (`summary_corpus_tests`) drives whole
/// corpora through this and accounts for the methods that never reach a completed tree.
pub(super) fn try_with_frozen_method_ir(
    class_bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    check: impl FnOnce(
        &CanonicalCfg,
        &NormalFlowView,
        &SsaTable,
        &Operations,
        &MethodCodeFacts,
        &Recovered,
    ) -> Result<(), String>,
) -> Result<(), String> {
    try_with_frozen_method_ir_debug(
        class_bytes,
        method_name,
        descriptor,
        Some(false),
        |canonical, view, ssa, operations, code, recovered, _| {
            check(canonical, view, ssa, operations, code, recovered)
        },
    )
}

fn with_frozen_method_pool(
    class_bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    check: impl FnOnce(
        &CanonicalCfg,
        &NormalFlowView,
        &SsaTable,
        &Operations,
        &MethodCodeFacts,
        &Recovered,
        &[CpEntryFacts],
    ),
) {
    try_with_frozen_method_ir_debug(
        class_bytes,
        method_name,
        descriptor,
        Some(false),
        |canonical, view, ssa, operations, code, recovered, pool| {
            check(canonical, view, ssa, operations, code, recovered, pool);
            Ok(())
        },
    )
    .expect("frozen method drive completes");
}

/// The same drive with the recovery's own debug flag exposed: the engine passes the class's own
/// debug-table presence, and a shape the debug walk alone produces is reachable only here.
pub(super) fn try_with_frozen_method_ir_debug(
    class_bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    debug: Option<bool>,
    check: impl FnOnce(
        &CanonicalCfg,
        &NormalFlowView,
        &SsaTable,
        &Operations,
        &MethodCodeFacts,
        &Recovered,
        &[CpEntryFacts],
    ) -> Result<(), String>,
) -> Result<(), String> {
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    let mut reader_budget = ample_budget();
    let snapshot = ArtifactSnapshot::open(
        ArtifactInput::bytes(class_bytes.to_vec()),
        &mut reader_budget,
    )
    .map_err(|error| format!("the frozen class does not open: {error:?}"))?;
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(class_bytes).to_hex().to_string()),
            length: class_bytes.len() as u64,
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
        std::slice::from_ref(&snapshot),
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
                owner: definition,
                name: JvmBytes(method_name.to_vec()),
                descriptor: JvmBytes(descriptor.to_vec()),
            },
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut reader_budget,
    )
    .map_err(|error| format!("the reader does not analyze the frozen method: {error:?}"))?;
    let ir = analysis.ir();
    let Some(canonical) = ir.canonical() else {
        return Err("no canonical CFG".to_owned());
    };
    let Some(ssa) = ir.ssa() else {
        return Err("no SSA".to_owned());
    };
    let Some(code) = ir.code() else {
        return Err("no decoded method facts".to_owned());
    };
    let operations = Operations::of(code, ir.constant_pool());
    let chains = crate::concat::plan_four_conditional_strings(
        ssa,
        canonical,
        &operations,
        &crate::build::FieldCopies::default(),
        &mut reader_budget,
    )
    .map_err(|error| format!("concat planning does not complete: {error:?}"))?;
    let view = NormalFlowView::build(canonical, &mut reader_budget)
        .map_err(|error| format!("the normal-flow projection does not exist: {error:?}"))?;
    let mut recovery_budget = ample_budget();
    let recovered = recover(
        RegionRecoveryInput {
            canonical,
            view: &view,
            ssa,
            operations: &operations,
            pool: ir.constant_pool(),
            chains: &chains,
            sites: &crate::init::Sites::empty(),
            code,
            method_synchronized: debug,
            return_is_boolean: false,
            profile: &crate::pass::JAVA_8,
            guarded_type_switch: None,
        },
        &mut recovery_budget,
    )
    .map_err(|error| format!("the frozen method recovery stops: {error:?}"))?;
    check(
        canonical,
        &view,
        ssa,
        &operations,
        code,
        &recovered,
        ir.constant_pool(),
    )
}

struct FiniteOwnerBcis {
    header_bci: u32,
    handler_bci: u32,
    join_bci: u32,
    throw_bci: u32,
    update_bci: u32,
}

fn assert_finite_owner(ir: RegionIr<'_>, expected: FiniteOwnerBcis, recovered: &Recovered) {
    let RegionIr {
        canonical,
        view,
        ssa,
        operations,
        code,
    } = ir;
    let FiniteOwnerBcis {
        header_bci,
        handler_bci,
        join_bci,
        throw_bci,
        update_bci,
    } = expected;
    assert!(recovered.fallbacks().is_empty());
    assert_eq!(recovered.claimed.len(), canonical.blocks().len());
    let mut budget = ample_budget();
    let proof = proved_loop_catch_joins(canonical, view, ssa, operations, code, &mut budget)
        .expect("finite loop-catch proof completes");
    let header = canonical
        .blocks()
        .iter()
        .find(|block| block.id().bci() == header_bci)
        .expect("loop header exists");
    let header_node = view.index_of(header.id()).expect("header is mapped");
    let handler = canonical
        .handler_rows()
        .iter()
        .find(|row| row.handler_bci() == handler_bci)
        .and_then(|row| row.handler())
        .expect("handler exists");
    let join = view
        .successors(view.index_of(handler).expect("handler is mapped"))
        .first()
        .copied()
        .expect("handler has its ordinary join");
    assert_eq!(view.id_of(join).expect("join identity").bci(), join_bci);
    assert!(
        proof
            .joins
            .contains(&(view.index_of(handler).expect("handler node"), join))
    );
    let owner = proof
        .terminal_owners
        .iter()
        .find(|owner| {
            owner.header == header_node
                && owner.handler == view.index_of(handler).expect("handler node")
                && owner.join == join
        })
        .expect("same proof publishes the finite terminal owner");
    let throw = canonical
        .throw_sites()
        .iter()
        .find(|site| site.bci() == throw_bci)
        .expect("terminal throw site exists");
    assert!(
        owner.blocks.contains(
            &view
                .index_of(throw.block())
                .expect("throw owner is in normal flow")
        )
    );
    let update = canonical
        .blocks()
        .iter()
        .find(|block| block.id().bci() == update_bci)
        .expect("induction update block exists");
    let update_node = view.index_of(update.id()).expect("update is mapped");
    assert!(!owner.blocks.contains(&update_node));
    assert_eq!(
        owner.row_ordinal,
        code.exception_handlers
            .iter()
            .find(|row| row.handler_bci == handler_bci)
            .expect("physical row matches handler")
            .ordinal
    );
}

#[test]
fn frozen_dv_finite_terminal_owners_match_both_loop_spellings() {
    with_frozen_method(
        DV,
        b"plainFor",
        b"([I)I",
        |canonical, view, ssa, operations, code, recovered, _pool| {
            assert_finite_owner(
                RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                },
                FiniteOwnerBcis {
                    header_bci: 4,
                    handler_bci: 35,
                    join_bci: 39,
                    throw_bci: 25,
                    update_bci: 39,
                },
                recovered,
            );
        },
    );
    with_frozen_method(
        DV,
        b"whileLoop",
        b"([I)I",
        |canonical, view, ssa, operations, code, recovered, _pool| {
            assert_finite_owner(
                RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                },
                FiniteOwnerBcis {
                    header_bci: 4,
                    handler_bci: 35,
                    join_bci: 39,
                    throw_bci: 25,
                    update_bci: 39,
                },
                recovered,
            );
        },
    );
}

#[test]
fn frozen_df_loop_catch_terminal_owner_is_inside_its_row() {
    with_frozen_method(
        DF,
        b"loopCatch",
        b"([I)I",
        |canonical, view, ssa, operations, code, recovered, _pool| {
            assert_finite_owner(
                RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                },
                FiniteOwnerBcis {
                    header_bci: 10,
                    handler_bci: 45,
                    join_bci: 50,
                    throw_bci: 36,
                    update_bci: 50,
                },
                recovered,
            );
            let row = code
                .exception_handlers
                .iter()
                .find(|row| row.handler_bci == 45)
                .expect("the frozen DF row exists");
            assert_eq!((row.start_bci, row.end_bci), (22, 42));
        },
    );
}

#[test]
fn finite_owner_proof_stops_atomically_at_budget_and_cancellation() {
    use jarde_reader::budget::{CancellationToken, Limits};

    with_frozen_method(
        DV,
        b"plainFor",
        b"([I)I",
        |canonical, view, ssa, operations, code, _, _pool| {
            let mut complete = ample_budget();
            proved_loop_catch_joins(canonical, view, ssa, operations, code, &mut complete)
                .expect("ample budget completes");
            let used = complete.usage().analysis_steps;
            assert!(used > 0);
            let mut stopped = Budget::new(Limits {
                analysis_steps: used - 1,
                elapsed_millis: u64::MAX,
                ..Limits::default()
            });
            assert!(matches!(
                proved_loop_catch_joins(canonical, view, ssa, operations, code, &mut stopped),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    ..
                })
            ));
            let token = CancellationToken::new();
            let mut cancelled = Budget::with_cancellation_token(
                Limits {
                    analysis_steps: u64::MAX,
                    elapsed_millis: u64::MAX,
                    ..Limits::default()
                },
                token.clone(),
            );
            token.cancel();
            assert!(matches!(
                proved_loop_catch_joins(canonical, view, ssa, operations, code, &mut cancelled),
                Err(StopReason::Cancelled { .. })
            ));
        },
    );
}

#[test]
fn finite_terminal_license_rejects_mutated_physical_rows() {
    with_frozen_method(
        DV,
        b"plainFor",
        b"([I)I",
        |canonical, view, ssa, operations, code, _, _pool| {
            let owner_count = |changed: MethodCodeFacts| {
                let mut budget = ample_budget();
                proved_loop_catch_joins(canonical, view, ssa, operations, &changed, &mut budget)
                    .expect("mutated physical table is a bounded refusal")
                    .terminal_owners
                    .len()
            };
            let mut wrong_range = code.clone();
            wrong_range.exception_handlers[0].end_bci = 25;
            assert_eq!(
                owner_count(wrong_range),
                0,
                "throw@25 falls outside the changed row"
            );

            let mut wrong_type = code.clone();
            wrong_type.exception_handlers[0].catch_type_index = Some(
                wrong_type.exception_handlers[0]
                    .catch_type_index
                    .expect("named catch")
                    .saturating_add(1),
            );
            assert_eq!(
                owner_count(wrong_type),
                0,
                "Code and canonical catch types disagree"
            );

            let mut shared_handler = code.clone();
            let mut competing = shared_handler.exception_handlers[0].clone();
            competing.ordinal = 99;
            competing.start_bci = 32;
            competing.end_bci = 40;
            shared_handler.exception_handlers.push(competing);
            assert_eq!(
                owner_count(shared_handler),
                0,
                "shared physical handler is refused"
            );

            let mut overlapping = code.clone();
            let mut competitor = overlapping.exception_handlers[0].clone();
            competitor.ordinal = 99;
            competitor.start_bci = 20;
            competitor.end_bci = 24;
            competitor.handler_bci = 60;
            overlapping.exception_handlers.push(competitor);
            assert_eq!(
                owner_count(overlapping),
                0,
                "overlapping physical row is refused"
            );
        },
    );
}

const RETRY_V2_DEBUG_JAVAC8: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v2-debug-javac8/RetryFixture.class"
);
const RETRY_V2_DEBUG_JAVAC23: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v2-debug-javac23/RetryFixture.class"
);
const RETRY_V2_NONE_JAVAC8: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v2-none-javac8/RetryFixture.class"
);
const RETRY_V2_NONE_JAVAC23: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v2-none-javac23/RetryFixture.class"
);
const RETRY_V3_DEBUG_JAVAC8: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v3-debug-javac8/RetryFixture.class"
);
const RETRY_V3_DEBUG_JAVAC23: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v3-debug-javac23/RetryFixture.class"
);
const RETRY_V3_NONE_JAVAC8: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v3-none-javac8/RetryFixture.class"
);
const RETRY_V3_NONE_JAVAC23: &[u8] = include_bytes!(
    "../../../../tests/fixtures/p3-loop-catch-retry/v3-none-javac23/RetryFixture.class"
);

fn retry_frozen_classes() -> [&'static [u8]; 8] {
    [
        RETRY_V2_DEBUG_JAVAC8,
        RETRY_V2_DEBUG_JAVAC23,
        RETRY_V2_NONE_JAVAC8,
        RETRY_V2_NONE_JAVAC23,
        RETRY_V3_DEBUG_JAVAC8,
        RETRY_V3_DEBUG_JAVAC23,
        RETRY_V3_NONE_JAVAC8,
        RETRY_V3_NONE_JAVAC23,
    ]
}

fn find_retry_loop(region: &Region, header_bci: u32) -> Option<&Region> {
    match region {
        Region::Loop {
            header,
            form: LoopForm::Endless,
            ..
        } if header.bci() == header_bci => Some(region),
        Region::Sequence { regions } => regions
            .iter()
            .find_map(|region| find_retry_loop(region, header_bci)),
        Region::Loop { body, .. } => body
            .iter()
            .find_map(|region| find_retry_loop(region, header_bci)),
        Region::Try { body, catches, .. } => find_retry_loop(body, header_bci).or_else(|| {
            catches
                .iter()
                .find_map(|clause| find_retry_loop(clause.body(), header_bci))
        }),
        Region::If {
            then_arm, else_arm, ..
        }
        | Region::CompoundIf {
            then_arm, else_arm, ..
        } => {
            find_retry_loop(then_arm, header_bci).or_else(|| find_retry_loop(else_arm, header_bci))
        }
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => groups
            .iter()
            .find_map(|group| find_retry_loop(&group.arm, header_bci)),
        Region::ShortCircuitValue { tail, .. } => tail
            .iter()
            .find_map(|region| find_retry_loop(region, header_bci)),
        Region::Guard {
            body: Some(body), ..
        } => find_retry_loop(body, header_bci),
        _ => None,
    }
}

fn collect_retry_transfers(
    region: &Region,
    breaks: &mut Vec<(u32, CanonicalBlockId)>,
    continues: &mut Vec<(u32, CanonicalBlockId)>,
) {
    match region {
        Region::LoopBreak {
            source_bci,
            loop_header,
        } => breaks.push((*source_bci, loop_header.clone())),
        Region::LoopContinue {
            source_bci,
            loop_header,
        } => continues.push((*source_bci, loop_header.clone())),
        Region::Sequence { regions } | Region::Loop { body: regions, .. } => {
            for region in regions {
                collect_retry_transfers(region, breaks, continues);
            }
        }
        Region::Try { body, catches, .. } => {
            collect_retry_transfers(body, breaks, continues);
            for clause in catches {
                collect_retry_transfers(clause.body(), breaks, continues);
            }
        }
        Region::If {
            then_arm, else_arm, ..
        }
        | Region::CompoundIf {
            then_arm, else_arm, ..
        } => {
            collect_retry_transfers(then_arm, breaks, continues);
            collect_retry_transfers(else_arm, breaks, continues);
        }
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
            for group in groups {
                collect_retry_transfers(&group.arm, breaks, continues);
            }
        }
        Region::ShortCircuitValue { tail, .. } => {
            for region in tail {
                collect_retry_transfers(region, breaks, continues);
            }
        }
        Region::Guard {
            body, finally_body, ..
        } => {
            if let Some(body) = body {
                collect_retry_transfers(body, breaks, continues);
            }
            if let Some(body) = finally_body {
                collect_retry_transfers(body, breaks, continues);
            }
        }
        _ => {}
    }
}

fn assert_retry_fixture(
    class: &[u8],
    protected_end: u32,
    handler_bci: u32,
    continue_bci: u32,
    loop_exit_bci: u32,
    caught_join_bci: u32,
) {
    with_frozen_method(
        class,
        b"test",
        b"()I",
        |canonical, view, ssa, operations, code, recovered, pool| {
            assert!(recovered.fallbacks().is_empty());
            assert_eq!(canonical.blocks().len(), 5);
            assert_eq!(recovered.claimed.len(), 5);
            assert_eq!(recovered.claimed.len(), canonical.blocks().len());

            let owners: Vec<_> = recovered
                .regions
                .iter()
                .flat_map(Region::blocks)
                .cloned()
                .collect();
            let unique: BTreeSet<_> = owners.iter().cloned().collect();
            let expected: BTreeSet<_> = canonical
                .blocks()
                .iter()
                .map(|block| block.id().clone())
                .collect();
            assert_eq!(
                owners.len(),
                5,
                "the completed Region tree has five physical owners"
            );
            assert_eq!(
                unique.len(),
                owners.len(),
                "no physical block is owned twice"
            );
            assert_eq!(unique, expected, "every canonical block is owned once");

            let header = canonical
                .blocks()
                .iter()
                .find(|block| block.id().bci() == 0)
                .expect("retry loop header block")
                .id();
            let mut guard_budget = ample_budget();
            let shape = crate::guard::catches(
                canonical,
                view,
                ssa,
                operations,
                pool,
                &code.exception_handlers,
                None,
                None,
                &crate::pass::JAVA_8,
                header,
                &mut guard_budget,
            )
            .expect("the guard catch proof completes")
            .expect("the method begins with its named try/catch");
            assert_eq!(shape.protected_end, protected_end);
            assert_eq!(shape.sites.len(), 1);
            assert_eq!(shape.sites[0].handler.bci(), handler_bci);
            assert_eq!(
                shape.join.as_ref().map(CanonicalBlockId::bci),
                Some(caught_join_bci)
            );

            let recovered_tree = Region::Sequence {
                regions: recovered.regions.clone(),
            };
            let loop_region = find_retry_loop(&recovered_tree, 0)
                .expect("the tree contains an Endless retry loop at header 0");
            let Region::Loop {
                body: loop_body,
                exit,
                ..
            } = loop_region
            else {
                unreachable!()
            };
            assert_eq!(
                exit.as_ref().map(CanonicalBlockId::bci),
                Some(loop_exit_bci)
            );
            let [
                Region::Try {
                    prefix,
                    body,
                    catches,
                    ..
                },
            ] = loop_body.as_slice()
            else {
                panic!("the Endless loop body is exactly the recovered try/catch");
            };
            assert!(prefix.is_empty());
            assert_eq!(catches.len(), 1);
            assert_eq!(catches[0].handler().bci(), handler_bci);

            let mut breaks = Vec::new();
            let mut protected_continues = Vec::new();
            collect_retry_transfers(body, &mut breaks, &mut protected_continues);
            assert_eq!(breaks.len(), 1, "the try's normal exit is one LoopBreak");
            assert!(
                protected_continues.is_empty(),
                "the protected body does not continue the retry loop"
            );
            assert_eq!(breaks[0].0, protected_end);
            assert_eq!(&breaks[0].1, header);
            let header_terminal = ssa
                .block(header)
                .and_then(|block| block.instructions().last())
                .expect("header has its physical terminal");
            assert_eq!(header_terminal.bci(), protected_end);
            assert!(matches!(
                operations.get(protected_end),
                Some(Operation::Transfer)
            ));
            let exit = exit.as_ref().expect("retry loop has a proved exit");
            assert!(
                canonical.edges().iter().any(|edge| edge.from() == header
                    && edge.to() == exit
                    && edge.kind() == CanonicalEdgeKind::Normal),
                "range-end goto has the real normal edge to the loop exit"
            );

            let catch_body = catches[0].body();
            let mut catch_breaks = Vec::new();
            let mut continues = Vec::new();
            collect_retry_transfers(catch_body, &mut catch_breaks, &mut continues);
            assert!(
                catch_breaks.is_empty(),
                "the catch does not break the retry loop"
            );
            assert_eq!(continues.len(), 1, "the catch has one LoopContinue");
            assert_eq!(continues[0].0, continue_bci);
            assert_eq!(&continues[0].1, header);
            let handler = catches[0].handler();
            let handler_terminal = ssa
                .block(handler)
                .and_then(|block| block.instructions().last())
                .expect("handler has its physical terminal");
            assert_eq!(handler_terminal.bci(), continue_bci);
            assert!(matches!(
                operations.get(continue_bci),
                Some(Operation::Transfer)
            ));
            assert!(
                canonical.edges().iter().any(|edge| edge.from() == handler
                    && edge.to() == header
                    && edge.kind() == CanonicalEdgeKind::Normal),
                "catch goto has the real normal back edge to header 0"
            );
        },
    );
}

#[test]
fn retry_try_catch_ownership_is_stable_across_eight_frozen_lanes() {
    for class in [
        RETRY_V2_DEBUG_JAVAC8,
        RETRY_V2_DEBUG_JAVAC23,
        RETRY_V2_NONE_JAVAC8,
        RETRY_V2_NONE_JAVAC23,
    ] {
        assert_retry_fixture(class, 46, 49, 92, 95, 95);
    }
    for class in [
        RETRY_V3_DEBUG_JAVAC8,
        RETRY_V3_DEBUG_JAVAC23,
        RETRY_V3_NONE_JAVAC8,
        RETRY_V3_NONE_JAVAC23,
    ] {
        assert_retry_fixture(class, 26, 29, 52, 55, 55);
    }
}

fn retry_shape_for_test(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    operations: &Operations,
    code: &MethodCodeFacts,
    pool: &[CpEntryFacts],
) -> (CanonicalBlockId, crate::guard::Catches) {
    let header = canonical
        .blocks()
        .iter()
        .find(|block| block.id().bci() == 0)
        .expect("frozen retry header exists")
        .id()
        .clone();
    let mut budget = ample_budget();
    let shape = crate::guard::catches(
        canonical,
        view,
        ssa,
        operations,
        pool,
        &code.exception_handlers,
        None,
        None,
        &crate::pass::JAVA_8,
        &header,
        &mut budget,
    )
    .expect("the real frozen guard facts complete")
    .expect("the real frozen method has one named retry catch");
    (header, shape)
}

fn retry_proof_for_test(
    ir: RegionIr<'_>,
    handlers: &[jarde_reader::classfile::ExceptionHandlerFact],
    header: &CanonicalBlockId,
    shape: &crate::guard::Catches,
    budget: &mut Budget,
) -> Result<Option<RetryLoopFacts>, StopReason> {
    let RegionIr {
        canonical,
        view,
        ssa,
        operations,
        code,
    } = ir;
    let chains = crate::concat::Plan::empty();
    let sites = crate::init::Sites::empty();
    let mut walker = Walker {
        canonical,
        edge_index: CanonicalEdgeIndex::from_canonical(canonical),
        view,
        ssa,
        operations,
        pool: &[],
        chains: &chains,
        sites: &sites,
        code,
        method_synchronized: None,
        has_reachable_explicit_monitor: false,
        return_is_boolean: false,
        handlers,
        profile: &crate::pass::JAVA_8,
        budget,
        catch_joins: BTreeSet::new(),
        loop_catch_terminal_owners: Vec::new(),
        fragmented: None,
        excluded_edge_nodes: BTreeSet::new(),
        visited: BTreeSet::new(),
        unclosed_tail_at: None,
        own_monitor: None,
        depth: 0,
    };
    walker.retry_loop_facts(header, shape, &[])
}

fn assert_retry_facts_refuse(
    ir: RegionIr<'_>,
    handlers: &[jarde_reader::classfile::ExceptionHandlerFact],
    header: &CanonicalBlockId,
    shape: &crate::guard::Catches,
    label: &str,
) {
    let mut budget = ample_budget();
    assert!(
        retry_proof_for_test(ir, handlers, header, shape, &mut budget)
            .expect("proof-level mutation is a bounded refusal")
            .is_none(),
        "retry proof admitted mutated evidence: {label}"
    );
}

fn assert_retry_refusal_preserves_completed_owners(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    operations: &Operations,
    code: &MethodCodeFacts,
    handlers: Vec<jarde_reader::classfile::ExceptionHandlerFact>,
) {
    let mut changed_code = code.clone();
    changed_code.exception_handler_count = handlers.len() as u32;
    changed_code.exception_handlers = handlers;
    let chains = crate::concat::Plan::empty();
    let sites = crate::init::Sites::empty();
    let mut budget = ample_budget();
    let recovered = recover(
        RegionRecoveryInput {
            canonical,
            view,
            ssa,
            operations,
            pool: &[],
            chains: &chains,
            sites: &sites,
            code: &changed_code,
            method_synchronized: Some(false),
            return_is_boolean: false,
            profile: &crate::pass::JAVA_8,
            guarded_type_switch: None,
        },
        &mut budget,
    )
    .expect("inconsistent physical facts produce a bounded recovery result");
    let tree = Region::Sequence {
        regions: recovered.regions.clone(),
    };
    assert!(
        find_retry_loop(&tree, 0).is_none(),
        "the refused physical row cannot publish the retry loop"
    );
    let owners: Vec<_> = recovered
        .regions
        .iter()
        .flat_map(Region::blocks)
        .cloned()
        .collect();
    let unique: BTreeSet<_> = owners.iter().cloned().collect();
    let expected: BTreeSet<_> = canonical
        .blocks()
        .iter()
        .map(|block| block.id().clone())
        .collect();
    assert_eq!(
        owners.len(),
        unique.len(),
        "ordinary overlap gate stays active"
    );
    assert_eq!(
        unique, expected,
        "fallback recovery still accounts for each real block"
    );
    assert!(
        recovered.claimed.is_empty(),
        "a refused retry proof leaves fallback owners without structured claims"
    );
}

#[test]
fn retry_proof_budget_used_minus_one_and_precancel_stop_inside_the_proof() {
    use jarde_reader::budget::{CancellationToken, Limits};

    for class in retry_frozen_classes() {
        with_frozen_method(
            class,
            b"test",
            b"()I",
            |canonical, view, ssa, operations, code, _, pool| {
                let ir = RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                };
                let (header, shape) =
                    retry_shape_for_test(canonical, view, ssa, operations, code, pool);
                let mut complete = ample_budget();
                assert!(
                    retry_proof_for_test(
                        ir,
                        &code.exception_handlers,
                        &header,
                        &shape,
                        &mut complete,
                    )
                    .expect("unbounded retry proof completes")
                    .is_some()
                );
                let used = complete.usage().analysis_steps;
                assert!(used > 0);

                let mut exhausted = Budget::new(Limits {
                    analysis_steps: used - 1,
                    elapsed_millis: u64::MAX,
                    ..Limits::default()
                });
                assert!(matches!(
                    retry_proof_for_test(
                        ir,
                        &code.exception_handlers,
                        &header,
                        &shape,
                        &mut exhausted,
                    ),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        ..
                    })
                ));

                let token = CancellationToken::new();
                token.cancel();
                let mut cancelled = Budget::with_cancellation_token(
                    Limits {
                        analysis_steps: u64::MAX,
                        elapsed_millis: u64::MAX,
                        ..Limits::default()
                    },
                    token,
                );
                assert!(matches!(
                    retry_proof_for_test(
                        ir,
                        &code.exception_handlers,
                        &header,
                        &shape,
                        &mut cancelled,
                    ),
                    Err(StopReason::Cancelled { .. })
                ));
            },
        );
    }
}

#[test]
fn retry_proof_rejects_mutated_physical_and_transfer_evidence() {
    use jarde_reader::classfile::ExceptionHandlerFact;

    for class in retry_frozen_classes() {
        with_frozen_method(
            class,
            b"test",
            b"()I",
            |canonical, view, ssa, operations, code, _, pool| {
                let (header, shape) =
                    retry_shape_for_test(canonical, view, ssa, operations, code, pool);
                let base_rows = code.exception_handlers.clone();
                let row = base_rows.first().expect("one physical named row").clone();
                let handler_bci = shape.sites[0].handler.bci();
                let alternate_block = canonical
                    .blocks()
                    .iter()
                    .map(|block| block.id())
                    .find(|block| {
                        block.bci() != header.bci()
                            && block.bci() != handler_bci
                            && Some(*block) != shape.join.as_ref()
                    })
                    .expect("a real non-header, non-handler block exists")
                    .clone();

                let ir = RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                };
                let mut wrong_start_rows = base_rows.clone();
                wrong_start_rows[0].start_bci = row.start_bci.saturating_add(1);
                assert_retry_facts_refuse(
                    ir,
                    &wrong_start_rows,
                    &header,
                    &shape,
                    "physical named row start disagrees with the protected header",
                );

                let mut wrong_type_rows = base_rows.clone();
                wrong_type_rows[0].catch_type_index = Some(
                    row.catch_type_index
                        .expect("the frozen row is named")
                        .wrapping_add(1),
                );
                assert_retry_facts_refuse(
                    ir,
                    &wrong_type_rows,
                    &header,
                    &shape,
                    "physical named catch type disagrees with the proved CatchSite",
                );

                let mut wrong_handler_rows = base_rows.clone();
                wrong_handler_rows[0].handler_bci = alternate_block.bci();
                assert_retry_facts_refuse(
                    ir,
                    &wrong_handler_rows,
                    &header,
                    &shape,
                    "physical handler target disagrees with canonical CatchSite",
                );

                let mut shared_handler_rows = base_rows.clone();
                let mut shared = row.clone();
                shared.ordinal = shared_handler_rows
                    .iter()
                    .map(|candidate| candidate.ordinal)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                shared.start_bci = row.end_bci;
                shared.end_bci = row.end_bci.saturating_add(1);
                shared_handler_rows.push(shared);
                assert_retry_facts_refuse(
                    ir,
                    &shared_handler_rows,
                    &header,
                    &shape,
                    "a second physical row shares the handler",
                );

                let mut overlapping_rows = base_rows.clone();
                let mut competing: ExceptionHandlerFact = row.clone();
                competing.ordinal = competing.ordinal.saturating_add(1);
                competing.start_bci = row.start_bci.saturating_add(1);
                competing.end_bci = row.end_bci.saturating_sub(1);
                competing.handler_bci = alternate_block.bci();
                overlapping_rows.push(competing);
                assert_retry_facts_refuse(
                    ir,
                    &overlapping_rows,
                    &header,
                    &shape,
                    "an overlapping physical handler row competes for protected bytes",
                );

                let mut missing_exit = shape.clone();
                missing_exit.join = None;
                assert_retry_facts_refuse(
                    ir,
                    &base_rows,
                    &header,
                    &missing_exit,
                    "retry shape has no proved normal exit",
                );

                let mut wrong_exit = shape.clone();
                wrong_exit.join = Some(alternate_block.clone());
                assert_retry_facts_refuse(
                    ir,
                    &base_rows,
                    &header,
                    &wrong_exit,
                    "guard normal exit disagrees with the header's real normal successor",
                );

                // Preserve the real SSA and canonical CFG, but vary only the decoded opcode fact used
                // by the retry certificate. This deliberately inconsistent proof input must not be
                // treated as a new physical class or a JVM behavior example.
                let changed_transfer_code = jarde_reader::classfile::MethodCodeFacts::from_parts(
                    code.max_stack,
                    code.max_locals,
                    code.code_span.clone(),
                    code.instructions
                        .iter()
                        .cloned()
                        .zip(code.operands().iter().cloned())
                        .map(|(instruction, mut operands)| {
                            if instruction.bci == row.end_bci {
                                operands.effective_opcode = 0x00;
                            }
                            (instruction, operands)
                        })
                        .collect(),
                    base_rows.clone(),
                    code.exception_handler_count,
                    code.execution.clone(),
                    code.stopped_at.clone(),
                    code.debug().clone(),
                );
                let changed_transfer_operations = Operations::of(&changed_transfer_code, &[]);
                assert_retry_facts_refuse(
                    RegionIr {
                        operations: &changed_transfer_operations,
                        code: &changed_transfer_code,
                        ..ir
                    },
                    &base_rows,
                    &header,
                    &shape,
                    "physical range-end opcode no longer states a goto transfer",
                );

                // Keep the real canonical graph and SSA. Change the end in both the physical row and
                // guard fact so the proof reaches its independently read SSA-tail check; the end is a
                // proof-layer mutation, not a new or JVM-verifier-valid class-file claim.
                let last_protected_throw = canonical
                    .throw_sites()
                    .iter()
                    .filter(|site| row.start_bci <= site.bci() && site.bci() < row.end_bci)
                    .map(|site| site.bci())
                    .max()
                    .expect("the real retry row protects a throw site");
                let mut short_rows = base_rows.clone();
                short_rows[0].end_bci = last_protected_throw.saturating_add(1);
                assert!(short_rows[0].end_bci < row.end_bci);
                let mut short_shape = shape.clone();
                short_shape.protected_end = short_rows[0].end_bci;
                assert_retry_facts_refuse(
                    ir,
                    &short_rows,
                    &header,
                    &short_shape,
                    "physical range end disagrees with the real SSA terminal transfer BCI",
                );

                // The unmodified real handler row is then passed through full recovery once with one
                // inconsistent physical target, proving the ordinary completed-tree owner gate remains
                // on the path after retry refusal. No JVM behavior is claimed for this mutation.
                assert_retry_refusal_preserves_completed_owners(
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                    wrong_handler_rows,
                );
            },
        );
    }
}

// Candidate additions to finite_loop_catch_tests.rs after the retry proof helpers.
// These are a private integration draft; adapt only the new RetryLoopFacts leaf fields
// when the implementation lands. They require no production visibility change.
const LOOP2_DEBUG: &[u8] = include_bytes!(
    "../../../../tests/fixtures/recover-branching-named-catch-retry-loops/original/debug/TestBreakInLoop2$TestCls.class"
);
const LOOP2_NO_DEBUG: &[u8] = include_bytes!(
    "../../../../tests/fixtures/recover-branching-named-catch-retry-loops/original/no-debug/TestBreakInLoop2$TestCls.class"
);

fn loop2_retry_classes() -> [&'static [u8]; 2] {
    [LOOP2_DEBUG, LOOP2_NO_DEBUG]
}

fn loop2_node_bcis(view: &NormalFlowView, nodes: &BTreeSet<usize>) -> BTreeSet<u32> {
    nodes
        .iter()
        .map(|node| {
            view.id_of(*node)
                .expect("retry fact node maps back to a block")
                .bci()
        })
        .collect()
}

fn assert_loop2_branching_retry_fixture(class: &[u8]) {
    with_frozen_method(
        class,
        b"test",
        b"(Ljava/util/List;)V",
        |canonical, view, ssa, operations, code, recovered, pool| {
            assert!(
                recovered.fallbacks().is_empty(),
                "complete original has no fallback: {:#?}",
                recovered.regions
            );
            assert_eq!(code.exception_handlers.len(), 1);
            let row = &code.exception_handlers[0];
            assert_eq!((row.start_bci, row.end_bci, row.handler_bci), (0, 6, 9));
            assert!(
                row.catch_type_index.is_some(),
                "the named Exception row remains named"
            );
            assert_eq!(
                canonical
                    .blocks()
                    .iter()
                    .map(|b| b.id().bci())
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([0, 9, 17, 19, 34])
            );
            assert_eq!(
                view.successor_ids(
                    canonical
                        .blocks()
                        .iter()
                        .find(|b| b.id().bci() == 0)
                        .unwrap()
                        .id()
                ),
                vec![
                    canonical
                        .blocks()
                        .iter()
                        .find(|b| b.id().bci() == 34)
                        .unwrap()
                        .id()
                        .clone()
                ]
            );
            for (from, to) in [(9, 17), (9, 19), (19, 0)] {
                assert!(
                    canonical
                        .edges()
                        .iter()
                        .any(|edge| edge.from().bci() == from
                            && edge.to().bci() == to
                            && edge.kind() == CanonicalEdgeKind::Normal),
                    "real normal edge {from}->{to} is present"
                );
            }
            assert!(canonical.edges().iter().any(|edge| edge.from().bci() == 0
                && edge.to().bci() == 9
                && edge.kind()
                    == (CanonicalEdgeKind::Exception {
                        handler_ordinal: row.ordinal
                    })));
            let covered_throw_bcis = canonical
                .throw_sites()
                .iter()
                .filter(|site| row.start_bci <= site.bci() && site.bci() < row.end_bci)
                .map(|site| site.bci())
                .collect::<Vec<_>>();
            assert_eq!(
                covered_throw_bcis,
                vec![2],
                "only funcB is protected by [0,6)"
            );
            assert!(
                matches!(operations.get(18), Some(Operation::Throw)),
                "throw leaf ends at athrow 18"
            );
            assert!(
                matches!(operations.get(20), Some(Operation::Invoke(target)) if target.name() == "clear")
            );
            assert!(
                matches!(operations.get(28), Some(Operation::Invoke(target)) if target.name() == "sleep")
            );
            assert!(
                matches!(operations.get(31), Some(Operation::Transfer)),
                "retry leaf ends in goto 31"
            );

            let owners = recovered
                .regions
                .iter()
                .flat_map(Region::blocks)
                .map(|b| b.bci())
                .collect::<Vec<_>>();
            let expected = BTreeSet::from([0, 9, 17, 19, 34]);
            assert_eq!(
                owners.len(),
                expected.len(),
                "tree has one occurrence per canonical owner"
            );
            assert_eq!(owners.iter().copied().collect::<BTreeSet<_>>(), expected);
            for bci in &expected {
                assert_eq!(owners.iter().filter(|owner| **owner == *bci).count(), 1);
            }

            let tree = Region::Sequence {
                regions: recovered.regions.clone(),
            };
            let retry_loop = find_retry_loop(&tree, 0).expect("one Endless loop owns header 0");
            let Region::Loop {
                body: loop_body,
                exit,
                ..
            } = retry_loop
            else {
                unreachable!()
            };
            assert_eq!(exit.as_ref().map(CanonicalBlockId::bci), Some(34));
            let [Region::Try { body, catches, .. }] = loop_body.as_slice() else {
                panic!("retry loop body remains exactly one try/catch");
            };
            assert_eq!(
                body.blocks()
                    .iter()
                    .map(|b| b.bci())
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([0])
            );
            assert_eq!(catches.len(), 1);
            assert_eq!(catches[0].handler().bci(), 9);
            let Region::If {
                branch,
                branch_bci,
                then_arm,
                else_arm,
                ..
            } = catches[0].body()
            else {
                panic!("handler 9 remains one conditional with two branch leaves");
            };
            assert_eq!(branch.bci(), 9);
            assert_eq!(*branch_bci, 14);
            let arms = [then_arm.blocks(), else_arm.blocks()];
            assert!(arms.iter().any(|arm| arm.iter().any(|b| b.bci() == 17)));
            assert!(arms.iter().any(|arm| arm.iter().any(|b| b.bci() == 19)));
            let throw_arm = arms
                .iter()
                .find(|arm| arm.iter().any(|b| b.bci() == 17))
                .unwrap();
            let retry_arm = arms
                .iter()
                .find(|arm| arm.iter().any(|b| b.bci() == 19))
                .unwrap();
            assert_eq!(
                throw_arm.iter().map(|b| b.bci()).collect::<BTreeSet<_>>(),
                BTreeSet::from([17])
            );
            assert_eq!(
                retry_arm.iter().map(|b| b.bci()).collect::<BTreeSet<_>>(),
                BTreeSet::from([19])
            );
            let mut breaks = Vec::new();
            let mut continues = Vec::new();
            collect_retry_transfers(body, &mut breaks, &mut continues);
            assert_eq!(
                breaks,
                vec![(
                    6,
                    canonical
                        .blocks()
                        .iter()
                        .find(|b| b.id().bci() == 0)
                        .unwrap()
                        .id()
                        .clone()
                )]
            );
            assert!(
                continues.is_empty(),
                "protected break is not a retry continue"
            );
            let mut catch_breaks = Vec::new();
            let mut catch_continues = Vec::new();
            collect_retry_transfers(catches[0].body(), &mut catch_breaks, &mut catch_continues);
            assert!(catch_breaks.is_empty());
            assert_eq!(
                catch_continues,
                vec![(
                    31,
                    canonical
                        .blocks()
                        .iter()
                        .find(|b| b.id().bci() == 0)
                        .unwrap()
                        .id()
                        .clone()
                )]
            );

            let (header, shape) =
                retry_shape_for_test(canonical, view, ssa, operations, code, pool);
            let mut budget = ample_budget();
            let proof = retry_proof_for_test(
                RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                },
                &code.exception_handlers,
                &header,
                &shape,
                &mut budget,
            )
            .expect("branching retry proof completes")
            .expect("proved exact Loop2 retry facts");
            assert_eq!(
                proof.owners,
                BTreeSet::from([
                    view.index_of(&header).unwrap(),
                    view.index_of(
                        &canonical
                            .blocks()
                            .iter()
                            .find(|b| b.id().bci() == 9)
                            .unwrap()
                            .id()
                            .clone()
                    )
                    .unwrap(),
                    view.index_of(
                        &canonical
                            .blocks()
                            .iter()
                            .find(|b| b.id().bci() == 17)
                            .unwrap()
                            .id()
                            .clone()
                    )
                    .unwrap(),
                    view.index_of(
                        &canonical
                            .blocks()
                            .iter()
                            .find(|b| b.id().bci() == 19)
                            .unwrap()
                            .id()
                            .clone()
                    )
                    .unwrap(),
                ])
            );
            assert_eq!(
                loop2_node_bcis(view, &proof.owners),
                BTreeSet::from([0, 9, 17, 19])
            );
        },
    );
}

#[test]
fn loop2_original_retry_tree_has_exact_four_owner_retry_shape_debug_and_nodebug() {
    for class in loop2_retry_classes() {
        assert_loop2_branching_retry_fixture(class);
    }
}

#[test]
fn loop2_retry_proof_used_minus_one_and_precancel_are_atomic() {
    use jarde_reader::budget::{CancellationToken, Limits};
    for class in loop2_retry_classes() {
        with_frozen_method(
            class,
            b"test",
            b"(Ljava/util/List;)V",
            |canonical, view, ssa, operations, code, _, pool| {
                let ir = RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                };
                let (header, shape) =
                    retry_shape_for_test(canonical, view, ssa, operations, code, pool);
                let mut complete = ample_budget();
                assert!(
                    retry_proof_for_test(
                        ir,
                        &code.exception_handlers,
                        &header,
                        &shape,
                        &mut complete,
                    )
                    .expect("unbounded proof completes")
                    .is_some()
                );
                let used = complete.usage().analysis_steps;
                assert!(used > 0);
                let mut short = Budget::new(Limits {
                    analysis_steps: used - 1,
                    elapsed_millis: u64::MAX,
                    ..Limits::default()
                });
                assert!(matches!(
                    retry_proof_for_test(ir, &code.exception_handlers, &header, &shape, &mut short,),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        ..
                    })
                ));
                let token = CancellationToken::new();
                token.cancel();
                let mut cancelled = Budget::with_cancellation_token(
                    Limits {
                        analysis_steps: u64::MAX,
                        elapsed_millis: u64::MAX,
                        ..Limits::default()
                    },
                    token,
                );
                assert!(matches!(
                    retry_proof_for_test(
                        ir,
                        &code.exception_handlers,
                        &header,
                        &shape,
                        &mut cancelled,
                    ),
                    Err(StopReason::Cancelled { .. })
                ));
            },
        );
    }
}

#[test]
fn loop2_retry_proof_refuses_mutated_range_shared_rows_wrong_transfer_and_nonthrow_leaf() {
    for class in loop2_retry_classes() {
        with_frozen_method(
            class,
            b"test",
            b"(Ljava/util/List;)V",
            |canonical, view, ssa, operations, code, _, pool| {
                let ir = RegionIr {
                    canonical,
                    view,
                    ssa,
                    operations,
                    code,
                };
                let (header, shape) =
                    retry_shape_for_test(canonical, view, ssa, operations, code, pool);
                let row = code.exception_handlers[0].clone();
                let mut wrong_range = code.exception_handlers.clone();
                wrong_range[0].end_bci = row.end_bci + 1;
                assert_retry_facts_refuse(
                    ir,
                    &wrong_range,
                    &header,
                    &shape,
                    "protected end crosses the proved header block",
                );
                let mut wrong_shape = shape.clone();
                wrong_shape.join = None;
                assert_retry_facts_refuse(
                    ir,
                    &code.exception_handlers,
                    &header,
                    &wrong_shape,
                    "missing normal exit",
                );
                let mut shared = code.exception_handlers.clone();
                let mut second = row.clone();
                second.ordinal += 1;
                second.start_bci = row.end_bci;
                second.end_bci = row.end_bci + 1;
                shared.push(second);
                assert_retry_facts_refuse(
                    ir,
                    &shared,
                    &header,
                    &shape,
                    "a second physical row shares handler 9",
                );

                for (bci, label) in [
                    (6_u32, "wrong protected exit transfer"),
                    (31, "wrong retry backedge transfer"),
                    (18, "throw leaf is no longer throw"),
                ] {
                    let changed = jarde_reader::classfile::MethodCodeFacts::from_parts(
                        code.max_stack,
                        code.max_locals,
                        code.code_span.clone(),
                        code.instructions
                            .iter()
                            .cloned()
                            .zip(code.operands().iter().cloned())
                            .map(|(mut instruction, mut operands)| {
                                if instruction.bci == bci {
                                    instruction.opcode = 0x00;
                                    operands.effective_opcode = 0x00;
                                }
                                (instruction, operands)
                            })
                            .collect(),
                        code.exception_handlers.clone(),
                        code.exception_handler_count,
                        code.execution.clone(),
                        code.stopped_at.clone(),
                        code.debug().clone(),
                    );
                    let changed_operations = Operations::of(&changed, &[]);
                    assert_retry_facts_refuse(
                        RegionIr {
                            operations: &changed_operations,
                            code: &changed,
                            ..ir
                        },
                        &changed.exception_handlers,
                        &header,
                        &shape,
                        label,
                    );
                }

                // The classfile reader builds the canonical graph from the physical branch operands.
                // A wrong retry target, external predecessor to a leaf, and an extra exceptional
                // predecessor need graph mutations in the reader input, not a fabricated set passed
                // only to this proof helper; cover them with dedicated frozen bytecode cases if the
                // normalizer exposes a narrow test constructor. Do not call a mutated-facts test JVM-valid.
            },
        );
    }
}

#[test]
fn loop2_real_reader_graphs_reject_external_entries_wrong_targets_return_leaf_and_shared_rows() {
    let neighbors: [(&str, &[u8]); 4] = [
        (
            "wrong-target",
            include_bytes!(
                "../../../../tests/fixtures/recover-branching-named-catch-retry-loops/rejections/wrong-retry-target/TestBreakInLoop2$TestCls.class"
            ),
        ),
        (
            "external-entry",
            include_bytes!(
                "../../../../tests/fixtures/recover-branching-named-catch-retry-loops/rejections/external-normal-entry-to-retry-leaf/TestBreakInLoop2$TestCls.class"
            ),
        ),
        (
            "return-leaf",
            include_bytes!(
                "../../../../tests/fixtures/recover-branching-named-catch-retry-loops/rejections/retry-throw-leaf-returns/TestBreakInLoop2$TestCls.class"
            ),
        ),
        (
            "shared-row",
            include_bytes!(
                "../../../../tests/fixtures/recover-branching-named-catch-retry-loops/rejections/duplicate-physical-handler-row/TestBreakInLoop2$TestCls.class"
            ),
        ),
    ];
    for (label, class) in neighbors {
        with_frozen_method_pool(
            class,
            b"test",
            b"(Ljava/util/List;)V",
            |canonical, view, ssa, operations, code, recovered, pool| {
                let header = canonical
                    .blocks()
                    .iter()
                    .find(|b| b.id().bci() == 0)
                    .unwrap()
                    .id()
                    .clone();
                let normal = |from, to| {
                    canonical.edges().iter().any(|e| {
                        e.from().bci() == from
                            && e.to().bci() == to
                            && e.kind() == CanonicalEdgeKind::Normal
                    })
                };
                match label {
                    "wrong-target" => {
                        assert!(normal(19, 34));
                        assert!(!normal(19, 0));
                    }
                    "external-entry" => {
                        assert!(normal(0, 19));
                        assert!(normal(9, 19));
                    }
                    "return-leaf" => {
                        assert_eq!(
                            code.instructions
                                .iter()
                                .find(|i| i.bci == 18)
                                .unwrap()
                                .opcode,
                            0xb1
                        );
                        assert!(!matches!(operations.get(18), Some(Operation::Throw)));
                    }
                    "shared-row" => assert_eq!(code.exception_handlers.len(), 2),
                    _ => unreachable!(),
                }
                let mut budget = ample_budget();
                let shape = crate::guard::catches(
                    canonical,
                    view,
                    ssa,
                    operations,
                    pool,
                    &code.exception_handlers,
                    None,
                    None,
                    &crate::pass::JAVA_8,
                    &header,
                    &mut budget,
                )
                .expect("real neighbor guard analysis completes");
                if let Some(shape) = shape {
                    assert!(
                        retry_proof_for_test(
                            RegionIr {
                                canonical,
                                view,
                                ssa,
                                operations,
                                code,
                            },
                            &code.exception_handlers,
                            &header,
                            &shape,
                            &mut budget,
                        )
                        .expect("bounded refusal")
                        .is_none(),
                        "new retry proof admitted {label}"
                    );
                }
                let owners: Vec<_> = recovered
                    .regions
                    .iter()
                    .flat_map(Region::blocks)
                    .cloned()
                    .collect();
                let unique: BTreeSet<_> = owners.iter().cloned().collect();
                assert_eq!(
                    owners.len(),
                    unique.len(),
                    "ordinary final ownership gate remains effective: {label}"
                );
                assert_eq!(
                    unique,
                    canonical
                        .blocks()
                        .iter()
                        .filter(|b| !canonical.unreachable().contains(b.id()))
                        .map(|b| b.id().clone())
                        .collect::<BTreeSet<_>>(),
                    "all real blocks remain owned: {label}"
                );
            },
        );
    }
}

#[test]
fn loop2_late_region_budget_stop_does_not_publish_a_partial_retry_loop() {
    for class in loop2_retry_classes() {
        with_frozen_method(
            class,
            b"test",
            b"(Ljava/util/List;)V",
            |canonical, view, ssa, operations, code, _, _pool| {
                let chains = crate::concat::Plan::empty();
                let sites = crate::init::Sites::empty();
                let mut complete = ample_budget();
                let result = recover(
                    RegionRecoveryInput {
                        canonical,
                        view,
                        ssa,
                        operations,
                        pool: &[],
                        chains: &chains,
                        sites: &sites,
                        code,
                        method_synchronized: Some(false),
                        return_is_boolean: false,
                        profile: &crate::pass::JAVA_8,
                        guarded_type_switch: None,
                    },
                    &mut complete,
                )
                .expect("complete bounded Region recovery");
                assert!(result.fallbacks().is_empty());
                let used = complete.usage().analysis_steps;
                assert!(used > 1);
                let mut short = Budget::new(jarde_reader::budget::Limits {
                    analysis_steps: used - 1,
                    elapsed_millis: u64::MAX,
                    ..jarde_reader::budget::Limits::default()
                });
                assert!(
                    matches!(
                        recover(
                            RegionRecoveryInput {
                                canonical,
                                view,
                                ssa,
                                operations,
                                pool: &[],
                                chains: &chains,
                                sites: &sites,
                                code,
                                method_synchronized: Some(false),
                                return_is_boolean: false,
                                profile: &crate::pass::JAVA_8,
                                guarded_type_switch: None,
                            },
                            &mut short,
                        ),
                        Err(StopReason::Budget {
                            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                            ..
                        })
                    ),
                    "late Stop must leave no returned half-loop"
                );
            },
        );
    }
}

#[path = "loop5_return_tail_tests.rs"]
mod loop5_return_tail_tests;
