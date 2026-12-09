use super::*;

#[test]
fn class_operands_spell_mutf8_without_descriptor_or_lossy_aliases() {
    for (raw, expected) in [
        ("p/𐐀Value", "p.𐐀Value"),
        ("[[Lp/𐐀Value;", "p.𐐀Value[][]"),
        ("[[I", "int[][]"),
        ("p/Value$Literal", "p.Value$Literal"),
        ("Lfoo", "Lfoo"),
        ("_", "_"),
    ] {
        assert_eq!(
            spell_class_operand(&JvmBytes::from_unicode(raw)).as_deref(),
            Some(expected)
        );
    }
    for raw in [
        "Lp/Value;",
        "p/😀",
        "p/1Value",
        "p/\0Value",
        "[",
        "[V",
        "[[Lp/Value",
    ] {
        assert_eq!(
            spell_class_operand(&JvmBytes::from_unicode(raw)),
            None,
            "{raw}"
        );
    }
    for raw in [
        vec![0xed, 0xa0, 0x80],
        vec![0xed, 0xa0, 0x81],
        vec![0xf0, 0x90, 0x90, 0x80],
    ] {
        assert_eq!(spell_class_operand(&JvmBytes(raw)), None);
    }
}
mod array_initializer_budget_tests;
mod constructor_predicate_local_type_tests;
mod disjoint_catch_slot_tests;
mod field_test_copy_tests;
mod loop3_constructor_store_tests;
mod loop5_catch_binding_tests;
mod multi_return_local_type_tests;
mod nested_parameter_snapshot_tests;
mod reference_constraints_tests;
mod source_local_snapshot_tests;
use crate::names::{AliasReason, SlotEvidence};

#[test]
fn boolean_iinc_cannot_justify_a_cross_catch_java_declaration() {
    // The verifier accepts `iinc` on a boolean's int-shaped slot, but Java cannot spell
    // `boolean value = value + 1`. A plain boolean store remains eligible.
    let boolean = Decided::Type(Type::Boolean);
    let integer = Decided::Type(Type::Int);
    assert!(!cross_exception_store_type_is_proven(Some(&boolean), true));
    assert!(cross_exception_store_type_is_proven(Some(&boolean), false));
    assert!(cross_exception_store_type_is_proven(Some(&integer), true));
}

/// The guard's family list is the one place the six value-level diagnoses are recognized, and
/// every string in it is stated by another site: the test pins them verbatim, and pins the
/// cascade lines the same diagnoses are accompanied by as *not* families of their own. A rename
/// at a render site would otherwise turn the guard off silently, which is the drift this list
/// exists to make impossible (`preserve-postfix-fallback-soundness`).
#[test]
fn value_level_refusals_are_the_six_diagnoses_and_not_their_cascade_lines() {
    for family in [
        "the copy at BCI 1 has no proved local assignment",
        "the value at BCI 6 is the value local 0 held at BCI 2, and the slot does not hold it at BCI 6: the slot's name would read the value the body wrote in between",
        "the dependency chain from BCI 3 to final consumer 8 is not bounded",
        "the saved producer at BCI 15 has 6 consumers, so one local binding cannot prove its execution count",
        "adapting this bound receiver would move its null failure from functional-value creation to invocation",
        "the parameter 1 of the invocation at BCI 17 is declared `java.util.Comparator` presents `CP$1` but the invocation requires `java.util.Comparator` and this layer has no safe reference conversion evidence",
    ] {
        assert!(value_level_refusal(family), "{family}");
    }
    for cascade in [
        "the saved producer at BCI 15 has no bounded final expression consumer",
        "the instruction at BCI 5 is not part of the provable subset",
        "the value at BCI 12 comes from an Other at BCI 9, which produces no expression this subset writes",
        "the value at BCI 16 was produced by a saved declaration this run could not commit",
        "the instruction at BCI 1 belongs to no shape this run verified: an allocation, a copy or a cast is presented only where a rule proved what it builds",
        "the statement at BCI 13 reads `local1`, and no statement of this body declared that local: the write that would have declared it was refused, so its name cannot be read here (P3 2b.2)",
    ] {
        assert!(!value_level_refusal(cascade), "{cascade}");
    }
}

fn test_definition(name: &str) -> jarde_reader::model::PhysicalDefinitionId {
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalVariant, SnapshotId,
    };
    jarde_reader::model::PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: SnapshotId("local-type-spelling-test".to_owned()),
        },
        class_bytes: ClassBytesId {
            digest: Digest(name.to_owned()),
            length: 0,
        },
        variant: PhysicalVariant::Base,
    }
}

fn test_member_target(
    member_definition: jarde_reader::model::PhysicalDefinitionId,
    member_type_parameters: usize,
) -> crate::report::MemberInnerTargetInput {
    use crate::report::MemberInnerSourceSegmentInput as Segment;
    let outer_definition = test_definition("pkg/Outer");
    crate::report::MemberInnerTargetInput {
        definition: member_definition.clone(),
        owner: JvmBytes::from_unicode("pkg/Outer$Member"),
        outer: JvmBytes::from_unicode("pkg/Outer"),
        simple_name: "Member".to_owned(),
        constructor_descriptor: JvmBytes::from_unicode("(Lpkg/Outer;)V"),
        capture_field: jarde_reader::model::JvmBytes::from_unicode("this$0"),
        generic_diamond: false,
        source_type_path: vec![
            Segment {
                definition: outer_definition,
                binary_name: jarde_reader::model::JvmBytes::from_unicode("pkg/Outer"),
                source_name: "pkg.Outer".to_owned(),
                type_parameter_count: 0,
                enclosing_binary_name: None,
                is_static: true,
            },
            Segment {
                definition: member_definition,
                binary_name: jarde_reader::model::JvmBytes::from_unicode("pkg/Outer$Member"),
                source_name: "pkg.Outer.Member".to_owned(),
                type_parameter_count: member_type_parameters,
                enclosing_binary_name: Some(jarde_reader::model::JvmBytes::from_unicode(
                    "pkg/Outer",
                )),
                is_static: false,
            },
        ],
    }
}

fn child_array_test_budget() -> Budget {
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

const HOISTED_ITERATOR_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-12/cf11-testnestedloops-baseline-root-v1/capture/legs/javac23-original/classes/cf11/UpstreamNestedLoops.class"
);
const SCOPE_REUSE_CLASS: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-scope/v8-debug/Scope.class");
const HOISTED_ITERATOR_DESCRIPTOR: &str = "(Ljava/util/List;Ljava/util/List;)V";

fn analyze_test_method(
    class: &[u8],
    name: &str,
    descriptor: &str,
    java_release: u16,
) -> (
    jarde_jvm::method_ir::MethodIrAnalysis,
    jarde_reader::model::PhysicalMethodId,
) {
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

    let mut budget = child_array_test_budget();
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("direct fixture class opens");
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(class).to_hex().to_string()),
            length: u64::try_from(class.len()).expect("class length fits u64"),
        },
        variant: PhysicalVariant::Base,
    };
    let method = PhysicalMethodId {
        owner: definition.clone(),
        name: JvmBytes::from_unicode(name),
        descriptor: JvmBytes::from_unicode(descriptor),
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
    let request = MethodAnalysisRequest {
        environment: ResolutionEnvironment {
            runtime: RuntimeView {
                physical: PhysicalView {
                    snapshot: snapshot.id().clone(),
                    scope: PhysicalScope::SnapshotAll,
                },
                profile: RuntimeProfile {
                    java_release,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                load_domain: domain.clone(),
            },
            domains: vec![domain],
            providers: Vec::new(),
        },
        method: method.clone(),
        stages: AnalysisStage::ALL.to_vec(),
    };
    (
        analyze_method_ir(&[snapshot], &request, &mut budget)
            .expect("the real fixture method completes SSA analysis"),
        method,
    )
}

#[test]
fn proved_int_array_subtract_uses_real_ir_and_keeps_existing_boundaries() {
    use jarde_reader::budget::{Budget, CancellationToken};

    const DEBUG: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-proved-loop-continue-ladder-joins/original/debug/classes/jadx/tests/integration/loops/TestContinueInLoop$TestCls.class"
    );
    const NO_DEBUG: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-proved-loop-continue-ladder-joins/original/no-debug/classes/jadx/tests/integration/loops/TestContinueInLoop$TestCls.class"
    );

    for class in [DEBUG, NO_DEBUG] {
        let (analysis, _) = analyze_test_method(class, "test", "([II)V", 8);
        let ir = analysis.ir();
        let ssa = ir.ssa().expect("same-run SSA");
        let code = ir.code().expect("decoded physical Code");
        let operations = Operations::of(code, ir.constant_pool());
        let fields = field::Plan::empty();

        let mut budget = compound_test_budget(1 << 25);
        let plan = CompoundAssignments::prove(ssa, &operations, &fields, None, &mut budget)
            .expect("complete array compound proof");
        let array_updates: Vec<_> = plan
            .updates
            .iter()
            .filter_map(|(store, update)| match *update {
                CompoundUpdate::Array { op_bci, op, .. } => Some((*store, op_bci, op)),
                CompoundUpdate::Field { .. } => None,
            })
            .collect();
        assert_eq!(
            array_updates.len(),
            2,
            "the real method has one += and one -="
        );
        assert_eq!(
            array_updates
                .iter()
                .map(|(_, _, op)| *op)
                .collect::<Vec<_>>(),
            vec![AssignOp::Add, AssignOp::Subtract]
        );
        for (store_bci, arithmetic_bci, op) in &array_updates {
            let expected_arith = match op {
                AssignOp::Add => ArithmeticOp::Add,
                AssignOp::Subtract => ArithmeticOp::Subtract,
                other => panic!("unexpected op {other:?}"),
            };
            assert!(matches!(
                operations.get(*arithmetic_bci),
                Some(Operation::Arithmetic { op: actual }) if *actual == expected_arith
            ));
            assert!(matches!(
                operations.get(*store_bci),
                Some(Operation::ArrayStore {
                    element: Some(Type::Int)
                })
            ));
        }

        // Substituting `isub` (0x64) with `imul` (0x68) now proves `AssignOp::Multiply` across all
        // 11 supported compound operators, while retaining the independent original addition.
        let (subtract_store, subtract_bci, _) = array_updates
            .iter()
            .find(|entry| entry.2 == AssignOp::Subtract)
            .copied()
            .expect("the original subtraction plan exists");
        let original_instruction = code
            .instructions
            .iter()
            .find(|instruction| instruction.bci == subtract_bci)
            .expect("subtraction instruction is physical Code");
        assert_eq!(original_instruction.opcode, 0x64);
        let mut multiply_class = class.to_vec();
        let opcode_offset = usize::try_from(code.code_span.start).expect("Code offset fits usize")
            + usize::try_from(subtract_bci).expect("BCI fits usize");
        multiply_class[opcode_offset] = 0x68;
        let (multiply_analysis, _) = analyze_test_method(&multiply_class, "test", "([II)V", 8);
        let multiply_ir = multiply_analysis.ir();
        let multiply_ssa = multiply_ir.ssa().expect("changed method still has SSA");
        let multiply_code = multiply_ir.code().expect("changed physical Code");
        let multiply_operations = Operations::of(multiply_code, multiply_ir.constant_pool());
        assert!(matches!(
            multiply_operations.get(subtract_bci),
            Some(Operation::Arithmetic {
                op: ArithmeticOp::Multiply
            })
        ));
        let mut multiply_budget = compound_test_budget(1 << 25);
        let multiply_plan = CompoundAssignments::prove(
            multiply_ssa,
            &multiply_operations,
            &fields,
            None,
            &mut multiply_budget,
        )
        .expect("multiply compound proof completes normally");
        assert!(matches!(
            multiply_plan.updates.get(&subtract_store),
            Some(CompoundUpdate::Array {
                op: AssignOp::Multiply,
                ..
            })
        ));
        assert_eq!(
            multiply_plan
                .updates
                .values()
                .filter(|update| matches!(**update, CompoundUpdate::Array { .. }))
                .count(),
            2,
            "both the original addition and substituted multiplication are proved"
        );

        // The plan is one transaction: an interrupted complete scan yields Stop, never the
        // earlier addition without the later subtraction decision.
        let completed_items = budget.usage().ir_items;
        assert!(completed_items > 1);
        let item_limit = completed_items - 1;
        let mut stopped_budget = Budget::new(jarde_reader::budget::Limits {
            ir_items: item_limit,
            elapsed_millis: u64::MAX,
            ..jarde_reader::budget::Limits::default()
        });
        assert!(matches!(
            CompoundAssignments::prove(ssa, &operations, &fields, None, &mut stopped_budget,),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                ..
            })
        ));
        assert_eq!(stopped_budget.usage().ir_items, item_limit);

        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled_budget = Budget::with_cancellation_token(
            jarde_reader::budget::Limits {
                ir_items: completed_items,
                elapsed_millis: u64::MAX,
                ..jarde_reader::budget::Limits::default()
            },
            token,
        );
        assert!(matches!(
            CompoundAssignments::prove(ssa, &operations, &fields, None, &mut cancelled_budget,),
            Err(crate::stop::StopReason::Cancelled { .. })
        ));
        assert_eq!(cancelled_budget.usage().ir_items, 0);
    }
}

fn static_prefix_test_fields(
    ir: &jarde_jvm::method_ir::MethodIr,
    operations: &Operations,
) -> field::Plan {
    let declaration = crate::facts::DeclaringClass::new("FO", 0);
    field::plan(
        ir.ssa().unwrap(),
        operations,
        &|_| None,
        field::FieldPlanContext {
            declaring: Some(&declaration),
            method_name: b"bump",
            method_descriptor: b"()I",
            class_fields: ir.class_fields(),
            superclass_writes: &[],
            declared_types: None,
        },
        &mut child_array_test_budget(),
    )
    .unwrap()
}

fn static_prefix_test_proof(
    ir: &jarde_jvm::method_ir::MethodIr,
    method: &jarde_reader::model::PhysicalMethodId,
    operations: &Operations,
    fields: &field::Plan,
    class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
    budget: &mut Budget,
) -> Result<Option<StaticPrefixReturn>, StopReason> {
    StaticPrefixReturn::prove(
        ir.canonical().unwrap(),
        ir.ssa().unwrap(),
        operations,
        ir.code().unwrap(),
        fields,
        class_fields,
        Some("FO"),
        ir.direct_super_class(),
        ir.direct_interfaces(),
        crate::names::SourceClassNames::default(),
        ir.class_attributes(),
        ir.class_methods(),
        Some(method),
        Some(&Type::Int),
        budget,
    )
}

#[test]
fn static_prefix_proves_two_real_copied_new_values_and_rejects_unwritable_declarations() {
    for class in [
        include_bytes!(
            "../../../../../tests/fixtures/recover-static-field-prefix-return/v8/FO.class"
        )
        .as_slice(),
        include_bytes!(
            "../../../../../tests/fixtures/recover-static-field-prefix-return/v8-javac8/FO.class"
        )
        .as_slice(),
    ] {
        let (analysis, method) = analyze_test_method(class, "bump", "()I", 8);
        let ir = analysis.ir();
        let operations = Operations::of(ir.code().unwrap(), ir.constant_pool());
        let fields = static_prefix_test_fields(ir, &operations);
        let proof = static_prefix_test_proof(
            ir,
            &method,
            &operations,
            &fields,
            ir.class_fields(),
            &mut child_array_test_budget(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(proof.chain, [0, 3, 4, 5, 6, 9]);
        assert_eq!((&*proof.owner_path, &*proof.name), ("FO", "i"));
        for flag in [
            ACC_FINAL_FIELD,
            ACC_VOLATILE_FIELD,
            crate::facts::ACC_STATIC,
        ] {
            let mut headers = ir.class_fields().unwrap().to_vec();
            headers[0].access_flags ^= flag;
            assert!(
                static_prefix_test_proof(
                    ir,
                    &method,
                    &operations,
                    &fields,
                    Some(&headers),
                    &mut child_array_test_budget()
                )
                .unwrap()
                .is_none()
            );
        }
        let mut headers = ir.class_fields().unwrap().to_vec();
        headers.push(headers[0].clone());
        assert!(
            static_prefix_test_proof(
                ir,
                &method,
                &operations,
                &fields,
                Some(&headers),
                &mut child_array_test_budget()
            )
            .unwrap()
            .is_none()
        );
        assert!(
            static_prefix_test_proof(
                ir,
                &method,
                &operations,
                &fields,
                None,
                &mut child_array_test_budget()
            )
            .unwrap()
            .is_none()
        );
        let mut wrong_method = method.clone();
        wrong_method.name.0 = b"missing".to_vec();
        assert!(
            static_prefix_test_proof(
                ir,
                &wrong_method,
                &operations,
                &fields,
                ir.class_fields(),
                &mut child_array_test_budget()
            )
            .unwrap()
            .is_none()
        );
    }
}

#[test]
fn static_prefix_rejects_real_non_one_subtract_and_old_value_consumers() {
    let class = include_bytes!(
        "../../../../../tests/fixtures/recover-static-field-prefix-return/v8/FO.class"
    );
    let (original, _) = analyze_test_method(class, "bump", "()I", 8);
    let start = original.ir().code().unwrap().code_span.start as usize;
    for edits in [
        vec![(3, 0x05)],
        vec![(4, 0x64)],
        vec![(3, 0x59), (4, 0x04), (5, 0x60)],
    ] {
        let mut control = class.to_vec();
        for (bci, opcode) in edits {
            control[start + bci] = opcode;
        }
        let (analysis, method) = analyze_test_method(&control, "bump", "()I", 8);
        let ir = analysis.ir();
        assert!(ir.ssa().is_some(), "the control has actual verified SSA");
        let operations = Operations::of(ir.code().unwrap(), ir.constant_pool());
        let fields = static_prefix_test_fields(ir, &operations);
        assert!(
            static_prefix_test_proof(
                ir,
                &method,
                &operations,
                &fields,
                ir.class_fields(),
                &mut child_array_test_budget()
            )
            .unwrap()
            .is_none()
        );
    }
}

#[test]
fn static_prefix_late_budget_and_ledger_cancellation_publish_no_certificate() {
    use jarde_reader::budget::CancellationToken;
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Debug)]
    struct Observer {
        charges: AtomicUsize,
        cancel_at: Option<usize>,
        token: CancellationToken,
    }
    impl LedgerObserver for Observer {
        fn entry(&self, site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
            if matches!(site, LedgerSite::Charge(_)) {
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
            }
        }
        fn refusal(
            &self,
            _site: LedgerSite,
            _dimension: Option<jarde_reader::budget::BudgetDimension>,
        ) {
        }
    }
    let class = include_bytes!(
        "../../../../../tests/fixtures/recover-static-field-prefix-return/v8/FO.class"
    );
    let (analysis, method) = analyze_test_method(class, "bump", "()I", 8);
    let ir = analysis.ir();
    let operations = Operations::of(ir.code().unwrap(), ir.constant_pool());
    let fields = static_prefix_test_fields(ir, &operations);
    let observer = Arc::new(Observer {
        charges: AtomicUsize::new(0),
        cancel_at: None,
        token: CancellationToken::new(),
    });
    let mut measured = child_array_test_budget();
    measured.with_ledger(
        OperationLedger::new(&measured).with_observer(observer.clone()),
        UsageOwner::Methods,
    );
    assert!(
        static_prefix_test_proof(
            ir,
            &method,
            &operations,
            &fields,
            ir.class_fields(),
            &mut measured
        )
        .unwrap()
        .is_some()
    );
    let mut limits = measured.limits().clone();
    limits.ir_items = measured.usage().ir_items - 1;
    let mut stopped = Budget::new(limits);
    assert!(matches!(
        static_prefix_test_proof(
            ir,
            &method,
            &operations,
            &fields,
            ir.class_fields(),
            &mut stopped
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::IrItems,
            at: Some(9),
            written: 0,
            ..
        })
    ));
    assert!(stopped.usage().analysis_steps > 6);
    assert_eq!(stopped.usage().ir_items, measured.usage().ir_items - 1);
    let charges = observer.charges.load(Ordering::SeqCst);
    assert!(charges > 6);
    let token = CancellationToken::new();
    let observer = Arc::new(Observer {
        charges: AtomicUsize::new(0),
        cancel_at: Some(charges),
        token: token.clone(),
    });
    let mut cancelled = Budget::with_cancellation_token(measured.limits().clone(), token);
    cancelled.with_ledger(
        OperationLedger::new(&cancelled).with_observer(observer.clone()),
        UsageOwner::Methods,
    );
    assert_eq!(
        static_prefix_test_proof(
            ir,
            &method,
            &operations,
            &fields,
            ir.class_fields(),
            &mut cancelled
        ),
        Err(StopReason::Cancelled { at: Some(9) })
    );
    assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
    assert_eq!(
        cancelled.usage().analysis_steps,
        measured.usage().analysis_steps
    );
    assert_eq!(cancelled.usage().ir_items, measured.usage().ir_items);
}

fn analyze_own_grid(
    class: &[u8],
    java_release: u16,
) -> (
    jarde_jvm::method_ir::MethodIrAnalysis,
    jarde_reader::model::PhysicalMethodId,
) {
    analyze_test_method(class, "ownGridDirect", "()[[LBase;", java_release)
}

#[test]
fn forward_conditional_carry_proves_real_retired_stack_phi_and_rejects_wrong_values() {
    let class = include_bytes!(
        "../../../../../tests/fixtures/cf11-ordinary-try-list-generic/admission/OrdinaryTryListFixture.class"
    );
    let context = iterator_test_context(class, "consume", "(Ljava/lang/Object;)V", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let canonical = ir.canonical().unwrap();
    let code = ir.code().unwrap();
    let operations = Operations::of(code, ir.constant_pool());
    let mut budget = child_array_test_budget();
    let ConditionalValueAttempt::Proved(proof) = prove_conditional_value(
        &context.regions[0],
        canonical,
        ssa,
        &operations,
        &mut budget,
    )
    .unwrap() else {
        panic!("the real conditional is already proved");
    };
    let producer = ssa
        .values_with_ids()
        .find_map(|(value, facts)| {
            matches!(facts.def(), Definition::Instruction { bci: 0, .. }).then_some(value)
        })
        .unwrap();
    let ir_ctx = ForwardCarryIr {
        canonical,
        ssa,
        operations: &operations,
        code,
    };
    let carry = prove_forward_conditional_carry(
        producer,
        &context.regions,
        Some(proof.phi),
        ir_ctx,
        &mut budget,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (carry.producer, carry.consumer, carry.join.bci()),
        (0, 12, 12)
    );
    let phi = ssa
        .phis()
        .iter()
        .find(|phi| phi.slot() == Slot::Stack(0))
        .unwrap();
    assert_eq!(
        phi.inputs(),
        [PhiInput::Value(producer), PhiInput::Value(producer)]
    );
    assert_eq!(ssa.value(phi.value()).replaced_by(), Some(producer));
    assert!(ssa.value(phi.value()).uses().is_empty());
    // The real varying conditional Phi is live and has mixed inputs; neither it nor an
    // unrelated value or an unstaged conditional can claim the retired carry certificate.
    for value in [proof.phi, proof.when_true, proof.when_false] {
        assert!(
            prove_forward_conditional_carry(
                value,
                &context.regions,
                Some(proof.phi),
                ir_ctx,
                &mut budget
            )
            .unwrap()
            .is_none()
        );
    }
    assert!(
        prove_forward_conditional_carry(producer, &context.regions, None, ir_ctx, &mut budget)
            .unwrap()
            .is_none()
    );
    let mut handler_code = code.clone();
    handler_code.exception_handler_count = 1;
    assert!(
        prove_forward_conditional_carry(
            producer,
            &context.regions,
            Some(proof.phi),
            ForwardCarryIr {
                code: &handler_code,
                ..ir_ctx
            },
            &mut budget
        )
        .unwrap()
        .is_none()
    );
    let mut extra_regions = context.regions.clone();
    extra_regions.push(context.regions[1].clone());
    assert!(
        prove_forward_conditional_carry(
            producer,
            &extra_regions,
            Some(proof.phi),
            ir_ctx,
            &mut budget
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn forward_conditional_carry_rejects_physical_mixed_and_extra_reader_controls() {
    use jarde_reader::classfile::test_class::single_method;
    // The same four-block diamond, with an independently evaluated carried int. Both
    // variants are real bytecode fed through frames/SSA; the SSA API stays read-only.
    let cases: &[(&[u8], bool)] = &[
        (
            &[
                0x10, 42, 0x03, 0x99, 0, 7, 0x04, 0xa7, 0, 4, 0x05, 0x60, 0x57, 0xb1,
            ],
            true,
        ),
        // One arm replaces the carried value: its Stack(0) Phi is mixed and remains live.
        (
            &[
                0x10, 42, 0x03, 0x99, 0, 10, 0x57, 0x10, 43, 0x04, 0xa7, 0, 4, 0x05, 0x60, 0x57,
                0xb1,
            ],
            false,
        ),
        // Both arms read the original in dup; their new alias definitions meet at the join.
        (
            &[
                0x10, 42, 0x03, 0x99, 0, 8, 0x59, 0x04, 0xa7, 0, 5, 0x59, 0x05, 0x60, 0x57, 0x57,
                0xb1,
            ],
            false,
        ),
        // Three physical arms meet at one join; even a same-value carry has three inputs.
        (
            &[
                0x10, 42, 0x03, 0x99, 0, 7, 0x04, 0xa7, 0, 12, 0x03, 0x99, 0, 7, 0x05, 0xa7, 0, 4,
                0x06, 0x60, 0x57, 0xb1,
            ],
            false,
        ),
    ];
    for (index, (bytes, accepted)) in cases.iter().enumerate() {
        let class = single_method(52, 4, 0, bytes);
        let context = iterator_test_context(&class, "method", "()V", 8);
        let ir = context.analysis.ir();
        let ssa = ir.ssa().unwrap();
        let canonical = ir.canonical().unwrap();
        let code = ir.code().unwrap();
        let operations = Operations::of(code, ir.constant_pool());
        let producer = ssa
            .values_with_ids()
            .find_map(|(value, facts)| {
                matches!(facts.def(), Definition::Instruction { bci: 0, .. }).then_some(value)
            })
            .unwrap();
        let mut budget = child_array_test_budget();
        let folded = ssa
            .phis()
            .iter()
            .find(|phi| phi.slot() == Slot::Stack(if index == 2 { 2 } else { 1 }))
            .unwrap()
            .value();
        if index == 1 {
            let mixed = ssa
                .phis()
                .iter()
                .find(|phi| phi.slot() == Slot::Stack(0))
                .unwrap();
            assert_ne!(mixed.inputs()[0], mixed.inputs()[1]);
            assert!(ssa.value(mixed.value()).replaced_by().is_none());
            assert!(!ssa.value(mixed.value()).uses().is_empty());
        }
        if index == 2 {
            assert!(
                ssa.value(producer)
                    .uses()
                    .iter()
                    .filter(|use_| use_.bci().is_some())
                    .count()
                    >= 2
            );
        }
        if index == 3 {
            let carry = ssa
                .phis()
                .iter()
                .find(|phi| phi.slot() == Slot::Stack(0))
                .unwrap();
            assert_eq!(carry.inputs().len(), 3);
        }
        assert_eq!(
            prove_forward_conditional_carry(
                producer,
                &context.regions,
                Some(folded),
                ForwardCarryIr {
                    canonical,
                    ssa,
                    operations: &operations,
                    code,
                },
                &mut budget
            )
            .unwrap()
            .is_some(),
            *accepted,
            "physical variant {index}"
        );
    }
    for class in [
        include_bytes!("../../../../../tests/fixtures/recover-inline-conditional-concat-operands/v8/ICN.class").as_slice(),
        include_bytes!("../../../../../tests/fixtures/recover-inline-conditional-concat-operands/v8-javac8/ICN.class").as_slice(),
    ] {
        let context = iterator_test_context(class, "armCall", "(Z)V", 8);
        let ir = context.analysis.ir();
        let ssa = ir.ssa().unwrap();
        let canonical = ir.canonical().unwrap();
        let code = ir.code().unwrap();
        let operations = Operations::of(code, ir.constant_pool());
        let mut budget = child_array_test_budget();
        let ConditionalValueAttempt::Proved(proof) = prove_conditional_value(
            &context.regions[0], canonical, ssa, &operations, &mut budget,
        ).unwrap() else {
            panic!("the original refused concat has a folded calling-arm conditional");
        };
        let (producer, facts) = ssa.values_with_ids().find(|(_, facts)| {
            matches!(facts.def(), Definition::Instruction { bci: 16, .. })
        }).expect("the real append receiver at BCI 16");
        assert!(matches!(facts.ty(), Value::Ref(_)));
        assert_eq!(facts.uses().len(), 3);
        assert_eq!(canonical.blocks().len(), 4);
        let Definition::Instruction { block, .. } = facts.def() else { unreachable!() };
        let instruction = ssa.block(block).unwrap().instructions().iter()
            .find(|instruction| instruction.bci() == 16).unwrap();
        let [(slot @ Slot::Stack(_), value)] = instruction.writes() else {
            panic!("append writes its one receiver result");
        };
        assert_eq!(*value, producer);
        assert_eq!(
            prove_carried_conditional_use(producer, *slot, &proof,
                &context.regions[0], canonical, ssa, &mut budget).unwrap(),
            Some(proof.consumer_bci),
            "the generic same-value carry premises alone match this refused object chain",
        );
        assert!(
            prove_forward_conditional_carry(
                producer,
                &context.regions,
                Some(proof.phi),
                ForwardCarryIr {
                    canonical,
                    ssa,
                    operations: &operations,
                    code,
                },
                &mut budget
            )
            .unwrap()
            .is_none(),
            "object construction/concat receivers retain their original ownership proof"
        );
    }
    let bi = include_bytes!(
        "../../../../../tests/fixtures/recover-conditional-rhs-field-compound/v8/BI.class"
    );
    let context = iterator_test_context(bi, "earlyRet", "([I)Z", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let canonical = ir.canonical().unwrap();
    assert!(
        canonical
            .edges()
            .iter()
            .any(|edge| edge.from().bci() >= edge.to().bci())
    );
    let code = ir.code().unwrap();
    let operations = Operations::of(code, ir.constant_pool());
    let producer = ssa
        .values_with_ids()
        .find_map(|(value, facts)| {
            matches!(facts.def(), Definition::Instruction { bci: 22, .. }).then_some(value)
        })
        .unwrap();
    assert_eq!(ssa.value(producer).uses().len(), 3);
    assert!(
        prove_forward_conditional_carry(
            producer,
            &context.regions,
            Some(producer),
            ForwardCarryIr {
                canonical,
                ssa,
                operations: &operations,
                code,
            },
            &mut child_array_test_budget()
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn forward_conditional_carry_late_budget_and_ledger_cancellation_return_no_certificate() {
    use jarde_reader::budget::CancellationToken;
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Debug)]
    struct ChargeObserver {
        charges: AtomicUsize,
        cancel_at: Option<usize>,
        token: CancellationToken,
    }
    impl LedgerObserver for ChargeObserver {
        fn entry(&self, site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
            if matches!(site, LedgerSite::Charge(_)) {
                let n = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(n) {
                    self.token.cancel();
                }
            }
        }
        fn refusal(
            &self,
            _site: LedgerSite,
            _dimension: Option<jarde_reader::budget::BudgetDimension>,
        ) {
        }
    }
    let class = include_bytes!(
        "../../../../../tests/fixtures/cf11-ordinary-try-list-generic/admission/OrdinaryTryListFixture.class"
    );
    let context = iterator_test_context(class, "consume", "(Ljava/lang/Object;)V", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let canonical = ir.canonical().unwrap();
    let code = ir.code().unwrap();
    let operations = Operations::of(code, ir.constant_pool());
    let producer = ssa
        .values_with_ids()
        .find_map(|(value, facts)| {
            matches!(facts.def(), Definition::Instruction { bci: 0, .. }).then_some(value)
        })
        .unwrap();
    let folded = ssa
        .phis()
        .iter()
        .find(|phi| phi.slot() == Slot::Stack(1))
        .unwrap()
        .value();
    let token = CancellationToken::new();
    let observer = Arc::new(ChargeObserver {
        charges: AtomicUsize::new(0),
        cancel_at: None,
        token: token.clone(),
    });
    let mut measured = child_array_test_budget();
    measured.with_ledger(
        OperationLedger::new(&measured).with_observer(observer.clone()),
        UsageOwner::Methods,
    );
    let ir_ctx = ForwardCarryIr {
        canonical,
        ssa,
        operations: &operations,
        code,
    };
    assert!(
        prove_forward_conditional_carry(
            producer,
            &context.regions,
            Some(folded),
            ir_ctx,
            &mut measured
        )
        .unwrap()
        .is_some()
    );
    let mut limits = measured.limits().clone();
    limits.ir_items = measured.usage().ir_items - 1;
    let mut stopped = Budget::new(limits);
    assert!(matches!(
        prove_forward_conditional_carry(
            producer,
            &context.regions,
            Some(folded),
            ir_ctx,
            &mut stopped
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::IrItems,
            written: 0,
            at: Some(0),
            ..
        })
    ));
    assert!(
        stopped.usage().analysis_steps > 0,
        "stop follows the actual conditional/carry census"
    );
    let charges = observer.charges.load(Ordering::SeqCst);
    assert!(charges > 2);
    let token = CancellationToken::new();
    let observer = Arc::new(ChargeObserver {
        charges: AtomicUsize::new(0),
        cancel_at: Some(charges),
        token: token.clone(),
    });
    let mut cancelled = Budget::with_cancellation_token(measured.limits().clone(), token);
    cancelled.with_ledger(
        OperationLedger::new(&cancelled).with_observer(observer.clone()),
        UsageOwner::Methods,
    );
    assert_eq!(
        prove_forward_conditional_carry(
            producer,
            &context.regions,
            Some(folded),
            ir_ctx,
            &mut cancelled
        ),
        Err(StopReason::Cancelled { at: Some(0) })
    );
    assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
    assert!(
        cancelled.usage().analysis_steps > 0,
        "cancellation is in the last proof charge, not pre-cancelled"
    );
}

struct IteratorTestContext {
    analysis: jarde_jvm::method_ir::MethodIrAnalysis,
    regions: Vec<Region>,
    reuse: reuse::Plan,
    names: NameTable,
    declarations: Declarations,
}

fn iterator_test_debug_locals(code: &jarde_reader::classfile::MethodCodeFacts) -> Vec<DebugLocal> {
    let jarde_reader::classfile::LocalDebugTable::Read(records) = code.debug() else {
        return Vec::new();
    };
    records
        .iter()
        .map(|record| {
            DebugLocal::over_raw(
                record.slot,
                record.name.clone(),
                record.start_bci,
                record.end_bci,
            )
        })
        .collect()
}

fn iterator_test_context(
    class: &[u8],
    name: &str,
    descriptor: &str,
    java_release: u16,
) -> IteratorTestContext {
    let (analysis, _) = analyze_test_method(class, name, descriptor, java_release);
    let ir = analysis.ir();
    let declaration = ir.declaration().expect("fixture method declaration");
    let canonical = ir.canonical().expect("fixture canonical CFG");
    let ssa = ir.ssa().expect("fixture SSA");
    let code = ir.code().expect("fixture bytecode facts");
    let operations = Operations::of(code, ir.constant_pool());
    let chains = crate::concat::Plan::empty();
    let sites = crate::init::Sites::empty();
    let mut budget = child_array_test_budget();
    let normal = crate::normal_flow::NormalFlowView::build(canonical, &mut budget)
        .expect("fixture normal-flow view");
    let regions = crate::region::recover(
        crate::region::RegionRecoveryInput {
            canonical,
            view: &normal,
            ssa,
            operations: &operations,
            pool: ir.constant_pool(),
            chains: &chains,
            sites: &sites,
            code,
            method_synchronized: Some(declaration.access_flags() & 0x0020 != 0),
            return_is_boolean: matches!(return_type(descriptor).as_ref(), Some(Type::Boolean)),
            profile: &crate::pass::JAVA_8,
            guarded_type_switch: None,
        },
        &mut budget,
    )
    .expect("fixture regions")
    .regions;
    let resources = resource_slots(&regions);
    let debug_locals = iterator_test_debug_locals(code);
    let reuse = reuse::plan(
        ssa,
        canonical,
        &operations,
        &regions,
        reuse::ReuseSlotInputs {
            slots: code.max_locals,
            parameters: declaration.parameter_slots(),
            debug: &debug_locals,
            resources: &resources,
        },
        &mut budget,
    )
    .expect("fixture split-aware reuse plan");
    let names = if declaration.access_flags() & 0x0008 == 0 {
        NameTable::build_with_receiver(
            declaration.parameter_slots(),
            code.max_locals,
            reuse.evidence(),
        )
    } else {
        NameTable::build(
            declaration.parameter_slots(),
            code.max_locals,
            reuse.evidence(),
        )
    };
    let facts = crate::facts::MethodFacts::new(name, descriptor, declaration.parameter_slots())
        .with_access_flags(declaration.access_flags());
    let parameter_types = facts.parameter_types();
    let declaring_class = String::from_utf8_lossy(&declaration.class_name().0).into_owned();
    let fields = crate::field::Plan::empty();
    let return_ty = return_type(descriptor);
    let declarations = declarations(
        &regions,
        canonical,
        ssa,
        &operations,
        &names,
        &reuse,
        facts.parameters(),
        facts.has_receiver(),
        Some(&declaring_class),
        &parameter_types,
        return_ty.as_ref(),
        &fields,
        &debug_locals,
        code,
        &sites,
        8,
        &[],
        None,
        &mut budget,
    )
    .expect("fixture declaration ownership plan");
    IteratorTestContext {
        analysis,
        regions,
        reuse,
        names,
        declarations,
    }
}

const LOOP_BODY_CATCH_DV_DEBUG_JAVAC8: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-loop-body-catch/DV-debug-javac8.class");
const LOOP_BODY_CATCH_DV_DEBUG_JAVAC23: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-loop-body-catch/DV-debug-javac23.class");
const LOOP_BODY_CATCH_DV_NONE_JAVAC8: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-loop-body-catch/DV-none-javac8.class");
const LOOP_BODY_CATCH_DV_NONE_JAVAC23: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-loop-body-catch/DV-none-javac23.class");
const REFERENCE_LOAD_CONSTRUCTOR_CONTROL: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-local-reference-write-compatibility/debug/javac23/CF11CharSequenceControl.class"
);
const REFERENCE_LOAD_STATIC_CONTROL: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-local-reference-write-compatibility/debug/javac23/CF11HandlerWriteControl.class"
);

fn reference_load_to_store(
    ssa: &SsaTable,
    operations: &Operations,
) -> (ValueId, CanonicalBlockId, u32, u32) {
    ssa.values_with_ids()
        .find_map(|(value_id, value)| {
            let Definition::Instruction { block, bci } = value.def() else {
                return None;
            };
            if !matches!(value.ty(), Value::Ref(_))
                || !matches!(operations.get(*bci), Some(Operation::Load { .. }))
            {
                return None;
            }
            let [usage] = value.uses() else { return None };
            let store = usage.bci()?;
            (usage.block() == block
                && matches!(operations.get(store), Some(Operation::Store { .. })))
            .then(|| (value_id, block.clone(), *bci, store))
        })
        .expect("fixture contains a reference Load stored in the same block")
}

fn reference_invoke_to_store(
    ssa: &SsaTable,
    operations: &Operations,
    wanted: InvokeKind,
    constructor: bool,
) -> (ValueId, CanonicalBlockId, u32, u32) {
    ssa.values_with_ids()
        .find_map(|(value_id, value)| {
            let Definition::Instruction { block, bci } = value.def() else {
                return None;
            };
            let Some(Operation::Invoke(target)) = operations.get(*bci) else {
                return None;
            };
            if !matches!(value.ty(), Value::Ref(_))
                || target.kind() != wanted
                || (target.name() == "<init>") != constructor
            {
                return None;
            }
            let [usage] = value.uses() else { return None };
            let store = usage.bci()?;
            (usage.block() == block
                && matches!(operations.get(store), Some(Operation::Store { .. })))
            .then(|| (value_id, block.clone(), *bci, store))
        })
        .expect("control fixture has the expected reference invoke/store")
}

#[test]
fn same_block_reference_load_is_presented_outside_try_for_fixed_dv_variants() {
    for (class, release) in [
        (LOOP_BODY_CATCH_DV_DEBUG_JAVAC8, 8),
        (LOOP_BODY_CATCH_DV_DEBUG_JAVAC23, 23),
        (LOOP_BODY_CATCH_DV_NONE_JAVAC8, 8),
        (LOOP_BODY_CATCH_DV_NONE_JAVAC23, 23),
    ] {
        let context = iterator_test_context(class, "forEach", "([I)I", release);
        let ir = context.analysis.ir();
        let ssa = ir.ssa().expect("fixed DV.forEach SSA");
        let code = ir.code().expect("fixed DV.forEach code");
        let operations = Operations::of(code, ir.constant_pool());
        let paths = region_paths(&context.regions);
        let (value, block, producer, store) = reference_load_to_store(ssa, &operations);
        assert_eq!((producer, store), (2, 3), "fixed DV.forEach parameter copy");
        let path = paths
            .paths
            .get(&block)
            .expect("presented block has a region path");
        assert!(
            !paths.tries.iter().any(|try_path| {
                path.starts_with(try_path) && path.get(try_path.len()) == Some(&0)
            }),
            "the parameter copy is outside every protected arm"
        );
        let mut budget = child_array_test_budget();
        assert!(
            presented_reference_store_value(
                ssa,
                &operations,
                &crate::init::Sites::empty(),
                &paths,
                value,
                &block,
                store,
                &mut budget,
            )
            .expect("local reference Load proof completes")
        );
        let mut limits = child_array_test_budget().limits().clone();
        limits.analysis_steps = budget.usage().analysis_steps - 1;
        let mut stopped = Budget::new(limits);
        assert!(
            matches!(
                presented_reference_store_value(
                    ssa,
                    &operations,
                    &crate::init::Sites::empty(),
                    &paths,
                    value,
                    &block,
                    store,
                    &mut stopped,
                ),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(2),
                    ..
                })
            ),
            "the full reference proof stops inside the new adjacency check"
        );
    }
}

#[test]
fn reference_load_adjacency_scan_propagates_budget_stop() {
    let context = iterator_test_context(LOOP_BODY_CATCH_DV_DEBUG_JAVAC23, "forEach", "([I)I", 23);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("fixed DV.forEach SSA");
    let block = ssa
        .blocks()
        .iter()
        .find(|block| {
            block
                .instructions()
                .iter()
                .any(|instruction| instruction.bci() == 4)
        })
        .expect("array local Load block");
    assert!(
        block
            .instructions()
            .iter()
            .any(|instruction| instruction.bci() == 5),
        "BCI 5 arraylength lies between local Load BCI 4 and later store BCI 8"
    );
    let mut budget = child_array_test_budget();
    assert!(
        !presented_load_is_immediate_predecessor(block.instructions(), 4, 8, &mut budget,)
            .expect("bounded adjacency scan completes")
    );
    let mut limits = child_array_test_budget().limits().clone();
    limits.analysis_steps = 0;
    let mut stopped = Budget::new(limits);
    assert!(
        matches!(
            presented_load_is_immediate_predecessor(block.instructions(), 4, 8, &mut stopped),
            Err(StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                at: Some(_),
                ..
            })
        ),
        "the scan propagates its budget stop instead of returning a refusal"
    );
}

fn assert_reference_invoke_outside_protected_arm_is_refused(
    class: &[u8],
    method: &str,
    descriptor: &str,
    release: u16,
    kind: InvokeKind,
    constructor: bool,
) {
    let context = iterator_test_context(class, method, descriptor, release);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("reference invoke SSA");
    let code = ir.code().expect("reference invoke code");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let (value, block, _producer, store) =
        reference_invoke_to_store(ssa, &operations, kind, constructor);
    let path = paths
        .paths
        .get(&block)
        .expect("invoke block has a region path");
    assert!(
        !paths
            .tries
            .iter()
            .any(|try_path| { path.starts_with(try_path) && path.get(try_path.len()) == Some(&0) }),
        "control invoke is outside a protected arm"
    );
    let mut budget = child_array_test_budget();
    assert!(
        !presented_reference_store_value(
            ssa,
            &operations,
            &crate::init::Sites::empty(),
            &paths,
            value,
            &block,
            store,
            &mut budget,
        )
        .expect("unprotected invoke refusal completes")
    );
}

#[test]
fn raw_field_descriptor_types_decode_mutf8_without_display_roundtrip() {
    let descriptor = JvmBytes::from_unicode("[[Lp/𐐀Type;");
    assert_eq!(
        descriptor_type_bytes(&descriptor.0),
        Some(Type::Reference("p.𐐀Type[][]".to_owned()))
    );
    assert_eq!(descriptor_type_bytes(b"Lp/\xed\xa0\x81;"), None);
    // U+FFFD is a distinct, scalar JVM name, but is not a Java identifier. Both inputs keep
    // their own physical descriptor; neither can be published as a Java source type.
    let surrogate = b"Lp/\xed\xa0\x81;";
    let replacement = b"Lp/\xef\xbf\xbd;";
    assert_ne!(surrogate, replacement);
    for raw in [surrogate, replacement] {
        assert!(
            jarde_reader::classfile::descriptor_facts(
                raw,
                jarde_reader::classfile::DescriptorKind::Field
            )
            .is_ok()
        );
        assert_eq!(descriptor_type_bytes(raw), None);
    }
}

#[test]
fn named_array_shape_uses_the_raw_frame_entry_from_real_ir() {
    let class = include_bytes!("../../../tests/fixtures/s1-raw-arrays/RawArrayUse.class");
    let (analysis, _) = analyze_test_method(class, "len", "([Lp/𐐀Type;)I", 8);
    let ir = analysis.ir();
    let ssa = ir.ssa().expect("fixture SSA");
    let operations = Operations::of(ir.code().expect("fixture code"), ir.constant_pool());
    let (_, array) = single_stack_read(instruction_at(ssa, 1).expect("arraylength at BCI 1"))
        .expect("arraylength reads one array");
    let raw = JvmBytes::from_unicode("[Lp/𐐀Type;");
    assert!(
        matches!(ssa.value(array).ty(), Value::Ref(RefType::Named { name, .. }) if name == &raw.0)
    );
    assert_eq!(
        array_of_value(ssa, &operations, array, 0),
        Some((Type::Reference("p.𐐀Type".to_owned()), 1))
    );
}

#[test]
fn raw_dynamic_rule_record_retains_names_and_both_bootstrap_types() {
    use jarde_reader::model::JvmBytes;
    let name = JvmBytes(b"\xed\xa0\x81".to_vec());
    let descriptor = JvmBytes::from_unicode("()Ltest/Function;");
    let sam = JvmBytes(b"(Lp/\xed\xa0\x81;)V".to_vec());
    let instantiated = JvmBytes::from_unicode("(Lp/𐐀;)V");
    let record = LambdaSite {
        use_site: 0,
        site_cp: 7,
        bootstrap_index: 0,
        sam_name: name.clone(),
        sam_descriptor: descriptor.clone(),
        evidence: lambda::Evidence {
            bootstrap: None,
            bootstrap_arguments: 3,
            sam_method_type: Some(sam.clone()),
            instantiated_method_type: Some(instantiated.clone()),
            implementation: None,
        },
        form: None,
        typed_reference: false,
        refusal: None,
        captures: Vec::new(),
        unclosed_body_bcis: None,
    }
    .record();
    assert_eq!(record.raw_sam_name, name);
    assert_eq!(record.raw_sam_descriptor, descriptor);
    assert_eq!(record.raw_sam_method_type, Some(sam));
    assert_eq!(record.raw_instantiated_method_type, Some(instantiated));
    assert_eq!(record.sam_name, "\\uD801");
    assert_eq!(record.instantiated_method_type.as_deref(), Some("(Lp/𐐀;)V"));
}

#[test]
fn invocation_reference_type_uses_raw_descriptor_not_escaped_display() {
    use jarde_reader::classfile::CpEntryKind;
    use jarde_reader::model::JvmBytes;

    let context = iterator_test_context(
        REFERENCE_LOAD_STATIC_CONTROL,
        "handlerWrite",
        "()Ljava/lang/Object;",
        23,
    );
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("fixture SSA");
    let code = ir.code().expect("fixture code");
    let operations = Operations::of(code, ir.constant_pool());
    let (value, _, producer, _) =
        reference_invoke_to_store(ssa, &operations, InvokeKind::Static, false);
    let index = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == producer)
        .and_then(|instruction| instruction.constant_pool_index)
        .expect("invocation CP index");
    for (descriptor, expected) in [
        (
            JvmBytes::from_unicode("()Lp/𐐀;"),
            Some(Type::Reference("p.𐐀".into())),
        ),
        (JvmBytes(b"()Lp/\xed\xa0\x81;".to_vec()), None),
        (JvmBytes(b"()Lp/\xed\xa0\x82;".to_vec()), None),
    ] {
        let mut pool = ir.constant_pool().to_vec();
        let entry = pool
            .iter_mut()
            .find(|entry| entry.index == index)
            .expect("method reference");
        let CpEntryKind::MethodRef {
            descriptor: called, ..
        } = &mut entry.kind
        else {
            panic!("fixture static call uses Methodref");
        };
        *called = descriptor.clone();
        let operations = Operations::of(code, &pool);
        let Some(Operation::Invoke(target)) = operations.get(producer) else {
            panic!("the decoder preserves the invocation");
        };
        assert_eq!(target.raw_descriptor(), &descriptor);
        assert_eq!(
            direct_reference_write_type(value, ssa, &operations),
            expected,
            "diagnostic descriptor {} must not invent a source type",
            target.descriptor()
        );
    }
}

#[test]
fn reference_constructor_and_static_invoke_still_require_protected_arms() {
    assert_reference_invoke_outside_protected_arm_is_refused(
        REFERENCE_LOAD_CONSTRUCTOR_CONTROL,
        "builderLength",
        "()I",
        23,
        InvokeKind::Special,
        true,
    );
    assert_reference_invoke_outside_protected_arm_is_refused(
        REFERENCE_LOAD_STATIC_CONTROL,
        "handlerWrite",
        "()Ljava/lang/Object;",
        23,
        InvokeKind::Static,
        false,
    );
}

const LOCAL_REFERENCE_WRITE_TARGET_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-local-reference-write-compatibility/debug/javac23/CF11OuterAssignmentTarget.class"
);
const LOCAL_REFERENCE_WRITE_CAST_READ_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-local-reference-write-compatibility/debug/javac23/CF11CastReadControl.class"
);
const LOCAL_REFERENCE_WRITE_SLOT_REUSE_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-local-reference-write-compatibility/debug/javac23/CF11SlotReuseControl.class"
);
const LOCAL_REFERENCE_WRITE_HANDLER_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-local-reference-write-compatibility/debug/javac23/CF11HandlerWriteControl.class"
);
const RAW_ALIAS_ESCAPE_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/cf11-structured-list-controls/UpstreamNestedLoops.class"
);

#[test]
fn raw_alias_escape_reference_lifetimes_keep_types_names_and_local_owners() {
    let context = iterator_test_context(
        RAW_ALIAS_ESCAPE_CLASS,
        "rawAliasEscape",
        "(Ljava/util/List;Ljava/util/List;)V",
        23,
    );
    let debug_rows = iterator_test_debug_locals(context.analysis.ir().code().expect("target code"))
        .into_iter()
        .filter(|local| local.slot() == 5)
        .collect::<Vec<_>>();
    assert_eq!(
        debug_rows
            .iter()
            .map(|local| local.range())
            .collect::<Vec<_>>(),
        vec![Some((32, 41)), Some((74, 82))]
    );
    assert!(debug_rows[0].range().unwrap().0 > 30);
    assert!(debug_rows[1].range().unwrap().0 > 72);
    let first = context
        .reuse
        .variable_at(5, 30)
        .expect("first init store identity");
    let second = context
        .reuse
        .variable_at(5, 72)
        .expect("second init store identity");
    assert_ne!(first, second);
    assert_eq!(first.index(), 0);
    assert_eq!(second.index(), 1);
    assert_eq!(
        context.reuse.evidence().get(5),
        Some(&SlotEvidence::Split(vec![
            Some(jarde_reader::model::JvmBytes::from_unicode("value")),
            Some(jarde_reader::model::JvmBytes::from_unicode("value")),
        ]))
    );
    assert_eq!(context.names.text(first), Some("value"));
    assert_eq!(context.names.text(second), Some("value_2"));
    assert_eq!(
        context.names.name(second).and_then(RenderedName::aliased),
        Some(AliasReason::Collision)
    );
    assert_eq!(
        context.declarations.decided.get(&first),
        Some(&Decided::Type(Type::Reference(
            "java.lang.Integer".to_owned()
        )))
    );
    assert_eq!(
        context.declarations.decided.get(&second),
        Some(&Decided::Type(Type::Reference(
            "java.lang.String".to_owned()
        )))
    );
    let (
        DeclarationPlacement::Local { owner: first_owner },
        DeclarationPlacement::Local {
            owner: second_owner,
        },
    ) = (
        context
            .declarations
            .placements
            .get(&first)
            .expect("first declaration placement"),
        context
            .declarations
            .placements
            .get(&second)
            .expect("second declaration placement"),
    )
    else {
        panic!("both reference identities have local declarations in their recovered loops");
    };
    assert_ne!(first_owner, second_owner);

    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("target SSA");
    let code = ir.code().expect("target code");
    let operations = Operations::of(code, ir.constant_pool());
    let uses = slot_uses(
        ssa,
        &operations,
        &context.reuse,
        &region_paths(&context.regions),
        &BTreeSet::new(),
    );
    for (variable, owner, has_read) in [(first, first_owner, true), (second, second_owner, false)] {
        let variable_uses = uses.get(&variable).expect("identity has slot accesses");
        assert!(variable_uses.iter().any(|use_| use_.written.is_some()));
        assert_eq!(
            variable_uses.iter().any(|use_| use_.read.is_some()),
            has_read,
            "only the first rawAliasEscape identity has an actual local load"
        );
        assert!(
            variable_uses
                .iter()
                .all(|use_| use_.path.as_ref() == Some(owner))
        );
    }
}

#[test]
fn raw_alias_escape_without_lvt_keeps_the_existing_unnamed_split() {
    let context = iterator_test_context(
        RAW_ALIAS_ESCAPE_CLASS,
        "rawAliasEscape",
        "(Ljava/util/List;Ljava/util/List;)V",
        23,
    );
    let ir = context.analysis.ir();
    let declaration = ir.declaration().expect("method declaration");
    let canonical = ir.canonical().expect("canonical CFG");
    let ssa = ir.ssa().expect("target SSA");
    let code = ir.code().expect("target code");
    let operations = Operations::of(code, ir.constant_pool());
    let resources = resource_slots(&context.regions);
    let mut budget = child_array_test_budget();
    let reuse = reuse::plan(
        ssa,
        canonical,
        &operations,
        &context.regions,
        reuse::ReuseSlotInputs {
            slots: code.max_locals,
            parameters: declaration.parameter_slots(),
            debug: &[],
            resources: &resources,
        },
        &mut budget,
    )
    .expect("no-LVT reference identity proof completes");
    assert_eq!(
        reuse.evidence().get(5),
        Some(&SlotEvidence::Split(vec![None, None]))
    );
    assert_eq!(reuse.variable_at(5, 30).map(LocalVariable::index), Some(0));
    assert_eq!(reuse.variable_at(5, 72).map(LocalVariable::index), Some(1));
}

#[test]
fn raw_alias_escape_rejects_ambiguous_or_incomplete_lvt_rows_atomically() {
    let context = iterator_test_context(
        RAW_ALIAS_ESCAPE_CLASS,
        "rawAliasEscape",
        "(Ljava/util/List;Ljava/util/List;)V",
        23,
    );
    let ir = context.analysis.ir();
    let declaration = ir.declaration().expect("method declaration");
    let canonical = ir.canonical().expect("canonical CFG");
    let ssa = ir.ssa().expect("target SSA");
    let code = ir.code().expect("target code");
    let operations = Operations::of(code, ir.constant_pool());
    let resources = resource_slots(&context.regions);
    let valid = iterator_test_debug_locals(code)
        .into_iter()
        .filter(|local| local.slot() == 5)
        .collect::<Vec<_>>();
    assert_eq!(valid.len(), 2);

    let malformed = [
        vec![
            DebugLocal::over(5, "value", 32, 41),
            DebugLocal::over(5, "value", 40, 82),
        ],
        vec![
            DebugLocal::over(5, "value", 32, 32),
            DebugLocal::over(5, "value", 74, 82),
        ],
        vec![
            DebugLocal::over(5, "value", 32, 41),
            DebugLocal::over(5, "value", 75, 82),
        ],
        vec![
            DebugLocal::over(5, "value", 32, 73),
            DebugLocal::over(5, "value", 74, 82),
        ],
        vec![valid[0].clone()],
        vec![
            valid[0].clone(),
            valid[1].clone(),
            DebugLocal::over(5, "value", 90, 100),
        ],
        vec![
            DebugLocal::over(5, "value", 0, 20),
            DebugLocal::over(5, "value", 20, 30),
        ],
    ];
    for records in malformed {
        let mut budget = child_array_test_budget();
        let reuse = reuse::plan(
            ssa,
            canonical,
            &operations,
            &context.regions,
            reuse::ReuseSlotInputs {
                slots: code.max_locals,
                parameters: declaration.parameter_slots(),
                debug: &records,
                resources: &resources,
            },
            &mut budget,
        )
        .expect("bad debug mapping declines the split without a partial plan");
        assert_eq!(reuse.variable_at(5, 30), reuse.variable_at(5, 72));
    }
}

#[test]
fn raw_alias_escape_full_reuse_plan_stops_atomically_during_lvt_matching() {
    use jarde_reader::budget::{Budget, CancellationToken, Limits};

    let context = iterator_test_context(
        RAW_ALIAS_ESCAPE_CLASS,
        "rawAliasEscape",
        "(Ljava/util/List;Ljava/util/List;)V",
        23,
    );
    let ir = context.analysis.ir();
    let declaration = ir.declaration().expect("method declaration");
    let canonical = ir.canonical().expect("canonical CFG");
    let ssa = ir.ssa().expect("target SSA");
    let code = ir.code().expect("target code");
    let operations = Operations::of(code, ir.constant_pool());
    let debug = iterator_test_debug_locals(code);
    let rows = debug
        .iter()
        .filter(|local| local.slot() == 5)
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter().map(|local| local.range()).collect::<Vec<_>>(),
        vec![Some((32, 41)), Some((74, 82))]
    );
    let resources = resource_slots(&context.regions);

    let run_plan = |budget: &mut Budget| {
        reuse::plan(
            ssa,
            canonical,
            &operations,
            &context.regions,
            reuse::ReuseSlotInputs {
                slots: code.max_locals,
                parameters: declaration.parameter_slots(),
                debug: &debug,
                resources: &resources,
            },
            budget,
        )
    };

    let mut complete_budget = child_array_test_budget();
    let complete_plan =
        run_plan(&mut complete_budget).expect("the full rawAliasEscape reuse plan completes");
    assert_eq!(
        complete_plan.evidence().get(5),
        Some(&SlotEvidence::Split(vec![
            Some(jarde_reader::model::JvmBytes::from_unicode("value")),
            Some(jarde_reader::model::JvmBytes::from_unicode("value")),
        ])),
        "the complete run must reach and accept the two actual slot-5 LVT rows"
    );
    let completed_steps = complete_budget.usage().analysis_steps;
    assert!(completed_steps > 1);

    // One fewer step than the successful plan should refuse its final matching charge. The
    // root run must confirm that this final charge is the second row's BCI 74 visit.
    let cut_limit = completed_steps - 1;
    let mut stopped_budget = Budget::new(Limits {
        analysis_steps: cut_limit,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    });
    let stopped = run_plan(&mut stopped_budget)
        .expect_err("a refused matching charge must return Stop, never a partial Plan");
    assert_eq!(
        stopped,
        StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            written: 0,
            limit: cut_limit,
            consumed: cut_limit,
            requested: 1,
            at: Some(74),
        }
    );
    assert_eq!(stopped_budget.usage().analysis_steps, cut_limit);

    let token = CancellationToken::new();
    token.cancel();
    let mut cancelled_budget = Budget::with_cancellation_token(
        Limits {
            analysis_steps: completed_steps,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        },
        token,
    );
    let cancelled = run_plan(&mut cancelled_budget)
        .expect_err("cancellation must return the existing Stop, never a partial Plan");
    assert!(
        matches!(cancelled, StopReason::Cancelled { .. }),
        "the plan must preserve the existing cancellation reason: {cancelled:?}"
    );
    assert_eq!(cancelled_budget.usage().analysis_steps, 0);
}

struct LocalReferenceWriteTestCase {
    context: IteratorTestContext,
    operations: Operations,
    variable: LocalVariable,
    first: FirstWrite,
    selected: Type,
    accesses: Vec<SlotUse>,
    resources: BTreeSet<u16>,
    parameters: u16,
    return_type: Option<Type>,
    has_exception_handlers: bool,
}

fn local_reference_write_test_case(
    class: &[u8],
    method: &str,
    descriptor: &str,
    target_name: &str,
) -> LocalReferenceWriteTestCase {
    let context = iterator_test_context(class, method, descriptor, 23);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("fixture method SSA");
    let code = ir.code().expect("fixture method code");
    let operations = Operations::of(code, ir.constant_pool());
    let mut cleanup_bcis = Vec::new();
    for region in &context.regions {
        region.elided_cleanup_bcis(&mut cleanup_bcis);
    }
    let paths = region_paths(&context.regions);
    let elided_cleanup = cleanup_bcis.into_iter().collect::<BTreeSet<_>>();
    let uses = slot_uses(ssa, &operations, &context.reuse, &paths, &elided_cleanup);
    let debug_matches = iterator_test_debug_locals(code)
        .into_iter()
        .filter(|local| local.name() == &jarde_reader::model::JvmBytes::from_unicode(target_name))
        .collect::<Vec<_>>();
    assert_eq!(
        debug_matches.len(),
        1,
        "{method}{descriptor}: expected one LVT record named {target_name:?}, found {}",
        debug_matches.len()
    );
    let target_debug = debug_matches
        .into_iter()
        .next()
        .expect("the unique target debug record was checked");
    let (target_start, target_end) = target_debug.range().unwrap_or_else(|| {
        panic!(
            "{method}{descriptor}: LVT record {target_name:?} in slot {} has no bounded range",
            target_debug.slot()
        )
    });
    let variable = context
        .reuse
        .variable_at(target_debug.slot(), target_start)
        .unwrap_or_else(|| {
            panic!(
                "{method}{descriptor}: reuse has no identity for LVT record {target_name:?}, slot {}, range {target_start}..{target_end}",
                target_debug.slot()
            )
        });
    let accesses = uses.get(&variable).unwrap_or_else(|| {
        panic!(
            "{method}{descriptor}: LVT record {target_name:?}, slot {}, range {target_start}..{target_end}, maps to {variable:?}, but that identity has no slot_uses",
            target_debug.slot()
        )
    });
    assert!(
        !accesses.is_empty(),
        "{method}{descriptor}: LVT record {target_name:?}, slot {}, range {target_start}..{target_end}, maps to {variable:?} with no accesses",
        target_debug.slot()
    );
    let accesses = accesses.clone();
    let first_use = accesses
        .iter()
        .filter(|access| access.written.is_some())
        .min_by_key(|access| (access.path.clone(), access.bci))
        .expect("target local has a first write");
    let written = first_use.written.expect("first access is a write");
    let first = FirstWrite {
        at: first_use.bci,
        written,
        stored: first_use.stored.unwrap_or(written),
    };
    let selected = direct_reference_write_type(first.stored, ssa, &operations)
        .expect("target's literal first write states a direct type");
    assert_eq!(selected, Type::Reference("java.lang.String".to_owned()));
    assert!(
        accesses.iter().any(|access| {
            access.written.is_some_and(|written| {
                let stored = access.stored.unwrap_or(written);
                access.bci > first.at
                    && direct_reference_write_type(stored, ssa, &operations)
                        == Some(Type::Reference("java.lang.Object".to_owned()))
            })
        }),
        "the target lifetime has a later direct Object write"
    );
    let declaration = ir.declaration().expect("fixture method declaration");
    let resources = resource_slots(&context.regions);
    let parameters = declaration.parameter_slots();
    let return_type = return_type(descriptor);
    let has_exception_handlers = !code.exception_handlers.is_empty();
    LocalReferenceWriteTestCase {
        context,
        operations,
        variable,
        first,
        selected,
        accesses,
        resources,
        parameters,
        return_type,
        has_exception_handlers,
    }
}

fn run_local_reference_write_test_case(
    case: &LocalReferenceWriteTestCase,
    accesses: &[SlotUse],
    return_type: Option<&Type>,
    cache: &mut crate::types::locals::PhysicalObjectWriteCache,
    budget: &mut Budget,
) -> Result<Option<Decided>, StopReason> {
    let ir = case.context.analysis.ir();
    local_reference_write_compatibility(
        case.variable,
        &case.first,
        &case.selected,
        accesses,
        &case.resources,
        case.has_exception_handlers,
        case.parameters,
        cache,
        ir.ssa().expect("fixture method SSA"),
        &case.operations,
        &case.context.reuse,
        return_type,
        budget,
    )
}

fn assert_local_reference_write_conflict(result: Option<Decided>) {
    assert!(
        matches!(
            result,
            Some(Decided::Unknown(NoType::ConflictingWrites { .. }))
        ),
        "a refused candidate keeps the existing structured conflict reason: {result:?}"
    );
}

#[test]
fn local_reference_write_compatibility_proves_real_object_return_fixture() {
    let case = local_reference_write_test_case(
        LOCAL_REFERENCE_WRITE_TARGET_CLASS,
        "noCastAssign",
        "(Ljava/util/List;)Ljava/lang/Object;",
        "target",
    );
    let mut cache = None;
    let mut budget = child_array_test_budget();
    let result = run_local_reference_write_test_case(
        &case,
        &case.accesses,
        case.return_type.as_ref(),
        &mut cache,
        &mut budget,
    )
    .expect("real fixture proof completes");
    assert_eq!(
        result,
        Some(Decided::Type(Type::Reference(
            "java.lang.Object".to_owned()
        )))
    );
    let object_writes = cache
        .as_ref()
        .and_then(|writes| writes.get(&case.variable.slot()))
        .expect("the real same-slot Object trigger is indexed");
    assert!(
        object_writes
            .iter()
            .any(|(bci, owner)| { *bci > case.first.at && *owner == Some(case.variable) })
    );
}

#[test]
fn local_reference_write_compatibility_rejects_omitted_duplicate_and_pathless_accesses() {
    let case = local_reference_write_test_case(
        LOCAL_REFERENCE_WRITE_TARGET_CLASS,
        "noCastAssign",
        "(Ljava/util/List;)Ljava/lang/Object;",
        "target",
    );
    let first_write = case.first.at;
    let later_object_write = case
        .accesses
        .iter()
        .find(|access| {
            access.bci > first_write
                && access.written.is_some_and(|written| {
                    let stored = access.stored.unwrap_or(written);
                    direct_reference_write_type(
                        stored,
                        case.context.analysis.ir().ssa().unwrap(),
                        &case.operations,
                    ) == Some(Type::Reference("java.lang.Object".to_owned()))
                })
        })
        .expect("actual later Object write access")
        .clone();

    // Omit the real first write but preserve the write count by duplicating the later access;
    // the physical same-identity census must reject the unequal occurrence multiset.
    let mut omitted = case.accesses.clone();
    let first_index = omitted
        .iter()
        .position(|access| access.bci == first_write && access.written.is_some())
        .expect("actual first write access");
    omitted.remove(first_index);
    omitted.push(later_object_write.clone());
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &case,
            &omitted,
            case.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("omitted-access control completes"),
    );

    // A duplicate local-read occurrence cannot disappear into a set during reconciliation.
    let mut duplicated = case.accesses.clone();
    let read = duplicated
        .iter()
        .find(|access| access.read.is_some())
        .expect("real local read")
        .clone();
    duplicated.push(read);
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &case,
            &duplicated,
            case.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("duplicate-access control completes"),
    );

    let mut pathless = case.accesses.clone();
    pathless
        .iter_mut()
        .find(|access| access.read.is_some())
        .expect("real local read")
        .path = None;
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &case,
            &pathless,
            case.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("pathless-access control completes"),
    );

    let mut no_reads = case.accesses.clone();
    for access in &mut no_reads {
        access.read = None;
    }
    no_reads.retain(|access| access.written.is_some());
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &case,
            &no_reads,
            case.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("no-read control completes"),
    );
}

#[test]
fn local_reference_write_compatibility_rejects_real_cast_read_handler_and_slot_reuse_controls() {
    let cast_read = local_reference_write_test_case(
        LOCAL_REFERENCE_WRITE_CAST_READ_CLASS,
        "castRead",
        "(Ljava/util/List;)I",
        "target",
    );
    // Keep the fixture's real SSA/regions/slot identities; confirm the target load really
    // feeds checkcast, then supply Object only to pass the helper's earlier descriptor gate
    // and isolate its actual non-Return consumer rejection.
    let ssa = cast_read
        .context
        .analysis
        .ir()
        .ssa()
        .expect("cast-read fixture SSA");
    let read = cast_read
        .accesses
        .iter()
        .find_map(|access| access.read.map(|value| (access.bci, value)))
        .expect("cast-read target local access");
    let load = ssa
        .blocks()
        .iter()
        .flat_map(|block| block.instructions())
        .find(|instruction| instruction.bci() == read.0)
        .expect("cast-read local load");
    let [(Slot::Stack(_), loaded)] = load.writes() else {
        panic!("cast-read local load emits one stack value")
    };
    let [consumer] = ssa.value(*loaded).uses() else {
        panic!("cast-read local load has one consumer")
    };
    assert!(matches!(
        cast_read
            .operations
            .get(consumer.bci().expect("cast consumer BCI")),
        Some(Operation::CheckCast { .. })
    ));
    let object_return = Type::Reference("java.lang.Object".to_owned());
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &cast_read,
            &cast_read.accesses,
            Some(&object_return),
            &mut cache,
            &mut budget,
        )
        .expect("cast-read control completes"),
    );
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &cast_read,
            &cast_read.accesses,
            cast_read.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("real int-return descriptor is refused"),
    );

    let handler = local_reference_write_test_case(
        LOCAL_REFERENCE_WRITE_HANDLER_CLASS,
        "handlerWrite",
        "()Ljava/lang/Object;",
        "target",
    );
    assert!(handler.has_exception_handlers);
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &handler,
            &handler.accesses,
            handler.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("handler-write control completes"),
    );

    let reuse = local_reference_write_test_case(
        LOCAL_REFERENCE_WRITE_SLOT_REUSE_CLASS,
        "afterStringLifetime",
        "(ZLjava/util/List;)Ljava/lang/Object;",
        "target",
    );
    let code = reuse
        .context
        .analysis
        .ir()
        .code()
        .expect("slot-reuse fixture method code");
    let previous_debug = iterator_test_debug_locals(code)
        .into_iter()
        .find(|local| local.name() == &jarde_reader::model::JvmBytes::from_unicode("first"))
        .expect("debug table states the previous source lifetime");
    let (previous_start, _) = previous_debug
        .range()
        .expect("previous source lifetime has a bounded range");
    let previous = reuse
        .context
        .reuse
        .variable_at(previous_debug.slot(), previous_start)
        .expect("reuse plan assigns the previous source lifetime");
    assert_eq!(previous, reuse.variable);
    assert_eq!(previous.slot(), reuse.variable.slot());
    let (target_start, _) = iterator_test_debug_locals(code)
        .into_iter()
        .find(|local| local.name() == &jarde_reader::model::JvmBytes::from_unicode("target"))
        .and_then(|local| local.range())
        .expect("target source lifetime has a bounded debug range");
    assert!(
        reuse
            .context
            .analysis
            .ir()
            .ssa()
            .expect("slot-reuse fixture SSA")
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .any(|instruction| {
                instruction.bci() < target_start
                    && instruction.reads().iter().any(|(slot, _)| {
                        *slot == Slot::Local(previous.slot())
                            && reuse
                                .context
                                .reuse
                                .variable_at(previous.slot(), instruction.bci())
                                == Some(previous)
                    })
            }),
        "the old source lifetime has a real same-slot read before the new target lifetime"
    );
    let mut cache = None;
    let mut budget = child_array_test_budget();
    assert_local_reference_write_conflict(
        run_local_reference_write_test_case(
            &reuse,
            &reuse.accesses,
            reuse.return_type.as_ref(),
            &mut cache,
            &mut budget,
        )
        .expect("the same-identity old receiver read refuses widening"),
    );
}

#[test]
fn local_reference_write_compatibility_stops_at_the_measured_final_return_consumer() {
    let case = local_reference_write_test_case(
        LOCAL_REFERENCE_WRITE_TARGET_CLASS,
        "noCastAssign",
        "(Ljava/util/List;)Ljava/lang/Object;",
        "target",
    );
    let ssa = case.context.analysis.ir().ssa().expect("fixture SSA");
    let read = case
        .accesses
        .iter()
        .find_map(|access| access.read.map(|value| (access.bci, value)))
        .expect("one actual local read");
    let load = ssa
        .blocks()
        .iter()
        .flat_map(|block| block.instructions())
        .find(|instruction| instruction.bci() == read.0)
        .expect("the local read instruction");
    let [(Slot::Stack(_), loaded)] = load.writes() else {
        panic!("the local read emits one stack value")
    };
    let [consumer] = ssa.value(*loaded).uses() else {
        panic!("the returned local value has one consumer")
    };
    let return_bci = consumer.bci().expect("actual return consumer BCI");

    let mut measured = child_array_test_budget();
    let mut measured_cache = None;
    assert_eq!(
        run_local_reference_write_test_case(
            &case,
            &case.accesses,
            case.return_type.as_ref(),
            &mut measured_cache,
            &mut measured,
        )
        .expect("unlimited proof completes"),
        Some(Decided::Type(Type::Reference(
            "java.lang.Object".to_owned()
        )))
    );
    let proof_usage = measured.usage().analysis_steps;
    assert!(proof_usage > 1);
    let proof_limit = proof_usage - 1;
    let mut limits = child_array_test_budget().limits().clone();
    limits.analysis_steps = proof_limit;
    let mut stopped = Budget::new(limits);
    let mut stopped_cache = None;
    let stop = run_local_reference_write_test_case(
        &case,
        &case.accesses,
        case.return_type.as_ref(),
        &mut stopped_cache,
        &mut stopped,
    )
    .expect_err("one less than measured complete proof usage must stop");
    assert!(
        matches!(
            stop,
            StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                at: Some(at),
                ..
            } if at == return_bci
        ),
        "the final real Return consumer owns the measured Stop: {stop:?}"
    );
    assert_eq!(stopped.usage().analysis_steps, proof_limit);
    assert!(
        stopped_cache.is_some(),
        "the physical trigger census completed first"
    );

    let mut cancelled = child_array_test_budget();
    cancelled.cancellation_token().cancel();
    let mut cancelled_cache = None;
    assert!(matches!(
        run_local_reference_write_test_case(
            &case,
            &case.accesses,
            case.return_type.as_ref(),
            &mut cancelled_cache,
            &mut cancelled,
        ),
        Err(StopReason::Cancelled { at: Some(_) })
    ));
    assert!(
        cancelled_cache.is_none(),
        "pre-cancellation publishes no partial census"
    );
    assert_eq!(cancelled.usage().analysis_steps, 0);
}

fn iterator_init_value(ssa: &SsaTable, store_bci: u32, slot: u16) -> ValueId {
    ssa.blocks()
        .iter()
        .flat_map(|block| block.instructions())
        .find(|instruction| instruction.bci() == store_bci)
        .and_then(|instruction| {
            instruction
                .writes()
                .iter()
                .find_map(|(written, value)| (*written == Slot::Local(slot)).then_some(*value))
        })
        .expect("the pinned init store writes the iterator local")
}

fn iterator_blank_declaration(name: &str, bci: u32) -> Stmt {
    Stmt::new(
        StmtKind::Declare {
            ty: Type::Reference("java.util.Iterator".to_owned()),
            source_type_name: None,
            name: name.to_owned(),
            value: None,
        },
        OriginSet::new(Origin::direct(bci)),
    )
}

fn call_iterator_declaration_gate(
    context: &IteratorTestContext,
    declarations: &Declarations,
    declared: &BTreeSet<LocalVariable>,
    statements: &[Stmt],
    path: &[u32],
    budget: &mut Budget,
) -> Result<Option<(Option<usize>, bool)>, StopReason> {
    let variable = context
        .reuse
        .variable_at(5, 33)
        .expect("iterator local identity");
    let name = context.names.text(variable).expect("iterator local name");
    iterator_declaration_for_loop(
        IteratorDeclEnv {
            declarations,
            declared,
            names: &context.names,
            reuse: &context.reuse,
        },
        IteratorLoopCandidate {
            statements,
            path,
            iterator_name: name,
            slot: 5,
            named_catch_slot: false,
            init_index: statements.len(),
            init_call_bci: 0,
            access_bcis: [33, 35, 45],
            init_store_bci: 33,
        },
        budget,
    )
}

fn iterator_foreach_ast(test_bci: u32, declaration_bci: u32) -> Stmt {
    let origin =
        OriginSet::new(Origin::direct(test_bci)).plus_derived(Origin::derived(declaration_bci));
    Stmt::new(
        StmtKind::ForEach {
            label: None,
            ty: Type::Reference("java.lang.Object".to_owned()),
            name: "iteratorElement".to_owned(),
            iterable: Expr::direct(ExprKind::Local("items".to_owned()), 1),
            body: Vec::new(),
        },
        origin,
    )
}

#[test]
fn ancestor_iterator_cleanup_requires_unique_direct_visible_iterator_row() {
    use jarde_reader::budget::{Budget, Limits};

    let mut context = iterator_test_context(
        HOISTED_ITERATOR_CLASS,
        "test",
        HOISTED_ITERATOR_DESCRIPTOR,
        8,
    );
    let variable = context.reuse.variable_at(5, 33).unwrap();
    let declaration = iterator_blank_declaration("local5", 33);
    let loop_stmt = iterator_foreach_ast(42, 33);
    let consumers = [(variable, 42)];

    let mut statements = vec![declaration.clone(), loop_stmt.clone()];
    let mut count = statements.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut statements,
        &mut count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("the exact visible iterator declaration is removable");
    assert_eq!(count, 1);
    assert_eq!(statements, vec![loop_stmt.clone()]);

    // Empty switch arms and catch clauses are real containers the final inspection and
    // removal walk through. One extra container consumes an additional analysis step in both
    // passes; a budget cut at the no-empty baseline must stop before removing the declaration.
    let target_switch_arm = SwitchArm {
        keys: vec![1],
        labels: None,
        default: false,
        fall_through: false,
        body: vec![declaration.clone(), loop_stmt.clone()],
    };
    let make_switch = |arms| {
        Stmt::new(
            StmtKind::Switch {
                value: Expr::direct(ExprKind::Integer(0), 30),
                arms,
            },
            OriginSet::new(Origin::direct(30)),
        )
    };
    let mut switch_baseline = vec![make_switch(vec![target_switch_arm.clone()])];
    let mut switch_baseline_count = 3;
    let mut switch_baseline_budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut switch_baseline,
        &mut switch_baseline_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut switch_baseline_budget,
    )
    .expect("the no-empty-arm AST removes its exact declaration");
    assert_eq!(switch_baseline_count, 2);
    let switch_step_limit = switch_baseline_budget.usage().analysis_steps;
    let empty_switch_arm = SwitchArm {
        keys: vec![0],
        labels: None,
        default: false,
        fall_through: false,
        body: Vec::new(),
    };
    let mut switch_with_empty = vec![make_switch(vec![empty_switch_arm, target_switch_arm])];
    let switch_before_stop = switch_with_empty.clone();
    let mut switch_count = 3;
    let mut switch_limits = child_array_test_budget().limits().clone();
    switch_limits.analysis_steps = switch_step_limit;
    let mut switch_budget = Budget::new(switch_limits);
    assert!(matches!(
        prune_proved_iterator_ancestor_declarations(
            &mut switch_with_empty,
            &mut switch_count,
            &consumers,
            &context.declarations,
            &context.names,
            &mut switch_budget,
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    assert_eq!(switch_count, 3);
    assert_eq!(switch_with_empty, switch_before_stop);

    let target_catch = crate::ast::CatchClause {
        ty: "java.lang.Exception".to_owned(),
        name: "error".to_owned(),
        body: vec![declaration.clone(), loop_stmt.clone()],
    };
    let make_try = |catches| {
        Stmt::new(
            StmtKind::Try {
                resources: Vec::new(),
                catches,
                body: Vec::new(),
                finally_body: None,
            },
            OriginSet::new(Origin::direct(30)),
        )
    };
    let mut catch_baseline = vec![make_try(vec![target_catch.clone()])];
    let mut catch_baseline_count = 3;
    let mut catch_baseline_budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut catch_baseline,
        &mut catch_baseline_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut catch_baseline_budget,
    )
    .expect("the no-empty-catch AST removes its exact declaration");
    assert_eq!(catch_baseline_count, 2);
    let catch_step_limit = catch_baseline_budget.usage().analysis_steps;
    let empty_catch = crate::ast::CatchClause {
        ty: "java.lang.RuntimeException".to_owned(),
        name: "ignored".to_owned(),
        body: Vec::new(),
    };
    let mut try_with_empty = vec![make_try(vec![empty_catch, target_catch])];
    let try_before_stop = try_with_empty.clone();
    let mut try_count = 3;
    let mut try_limits = child_array_test_budget().limits().clone();
    try_limits.analysis_steps = catch_step_limit;
    let mut try_budget = Budget::new(try_limits);
    assert!(matches!(
        prune_proved_iterator_ancestor_declarations(
            &mut try_with_empty,
            &mut try_count,
            &consumers,
            &context.declarations,
            &context.names,
            &mut try_budget,
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    assert_eq!(try_count, 3);
    assert_eq!(try_with_empty, try_before_stop);

    let mut repeated_variable = vec![declaration.clone(), loop_stmt.clone()];
    let mut repeated_count = repeated_variable.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut repeated_variable,
        &mut repeated_count,
        &[(variable, 42), (variable, 43)],
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("ambiguous consumer plan is optional proof failure");
    assert_eq!(repeated_count, 2);
    assert_eq!(
        repeated_variable,
        vec![declaration.clone(), loop_stmt.clone()]
    );

    let mut same_test_other_variable = vec![declaration.clone(), loop_stmt.clone()];
    let mut same_test_count = same_test_other_variable.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut same_test_other_variable,
        &mut same_test_count,
        &[(variable, 42), (LocalVariable::whole(0), 42)],
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("one test cannot be claimed by different local variables");
    assert_eq!(same_test_count, 2);
    assert_eq!(
        same_test_other_variable,
        vec![declaration.clone(), loop_stmt.clone()]
    );

    let mut unrelated_relation = vec![declaration.clone(), loop_stmt.clone()];
    let mut unrelated_count = unrelated_relation.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut unrelated_relation,
        &mut unrelated_count,
        &[(variable, 42), (LocalVariable::whole(0), 99)],
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("an unrelated missing relation does not block a unique proven consumer");
    assert_eq!(unrelated_count, 1);
    assert_eq!(unrelated_relation, vec![loop_stmt.clone()]);

    let mut derived_declaration = declaration.clone();
    derived_declaration.origin = OriginSet::new(Origin::derived(33));
    let mut derived_statements = vec![derived_declaration.clone(), loop_stmt.clone()];
    let mut derived_count = derived_statements.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut derived_statements,
        &mut derived_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("a derived-only declaration anchor is not removable");
    assert_eq!(derived_count, 2);
    assert_eq!(
        derived_statements,
        vec![derived_declaration, loop_stmt.clone()]
    );

    // Optional cleanup must require the exact empty declaration and the same real ancestor
    // scope; these are internal AST metamorphisms, not additional JVM fixtures.
    let mut initialized = declaration.clone();
    if let StmtKind::Declare { value, .. } = &mut initialized.kind {
        *value = Some(Expr::direct(ExprKind::Null, 33));
    }
    let mut initialized_tree = vec![initialized.clone(), loop_stmt.clone()];
    let mut initialized_count = initialized_tree.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut initialized_tree,
        &mut initialized_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("initialized declaration is an optional proof refusal");
    assert_eq!(initialized_count, 2);
    assert_eq!(initialized_tree, vec![initialized, loop_stmt.clone()]);

    let duplicate_same_anchor = Stmt::new(
        StmtKind::Assign {
            name: "local5".to_owned(),
            value: Expr::direct(ExprKind::Integer(1), 33),
        },
        OriginSet::new(Origin::direct(33)),
    );
    let mut duplicate_tree = vec![
        declaration.clone(),
        duplicate_same_anchor.clone(),
        loop_stmt.clone(),
    ];
    let mut duplicate_count = duplicate_tree.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut duplicate_tree,
        &mut duplicate_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("same-anchor non-declaration is an optional proof refusal");
    assert_eq!(duplicate_count, 3);
    assert_eq!(
        duplicate_tree,
        vec![
            declaration.clone(),
            duplicate_same_anchor,
            loop_stmt.clone()
        ]
    );

    let sibling_scope = Stmt::new(
        StmtKind::If {
            cond: Expr::direct(ExprKind::Boolean(true), 30),
            then_body: vec![declaration.clone()],
            else_body: vec![loop_stmt.clone()],
        },
        OriginSet::new(Origin::direct(30)),
    );
    let mut sibling_tree = vec![sibling_scope.clone()];
    let mut sibling_count = sibling_tree.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut sibling_tree,
        &mut sibling_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("a sibling declaration cannot authorize the loop");
    assert_eq!(sibling_count, 1);
    assert_eq!(sibling_tree, vec![sibling_scope]);

    let header_only = Stmt::new(
        StmtKind::For {
            label: None,
            init: Box::new(declaration.clone()),
            cond: Expr::direct(ExprKind::Boolean(true), 31),
            update: Box::new(Stmt::new(
                StmtKind::Assign {
                    name: "counter".to_owned(),
                    value: Expr::direct(ExprKind::Integer(1), 32),
                },
                OriginSet::new(Origin::direct(32)),
            )),
            body: vec![loop_stmt.clone()],
        },
        OriginSet::new(Origin::direct(31)),
    );
    let mut header_tree = vec![header_only.clone()];
    let mut header_count = header_tree.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut header_tree,
        &mut header_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("a for-init declaration is not visible to the nested body proof");
    assert_eq!(header_count, 1);
    assert_eq!(header_tree, vec![header_only]);

    let mut foreign_anchor = loop_stmt.clone();
    let method = context
        .analysis
        .ir()
        .declaration()
        .unwrap()
        .identity()
        .clone();
    foreign_anchor.origin =
        OriginSet::new(Origin::direct(42)).plus_derived(Origin::derived(33).in_method(&method));
    let mut foreign_statements = vec![declaration.clone(), foreign_anchor];
    let mut foreign_count = foreign_statements.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut foreign_statements,
        &mut foreign_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("a foreign origin cannot authorize local declaration removal");
    assert_eq!(foreign_count, 2);

    let original_type = {
        let owner_rows = context.declarations.at_region.get_mut(&vec![1]).unwrap();
        let owner_row = owner_rows
            .iter_mut()
            .find(|row| row.variable == variable)
            .unwrap();
        std::mem::replace(
            &mut owner_row.ty,
            Type::Reference("java.lang.String".to_owned()),
        )
    };
    let mut wrong_type = vec![declaration.clone(), loop_stmt.clone()];
    let mut wrong_count = wrong_type.len();
    let mut budget = child_array_test_budget();
    prune_proved_iterator_ancestor_declarations(
        &mut wrong_type,
        &mut wrong_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut budget,
    )
    .expect("a non-Iterator declaration plan is optional proof failure");
    assert_eq!(wrong_count, 2);
    assert_eq!(wrong_type, vec![declaration.clone(), loop_stmt.clone()]);
    context
        .declarations
        .at_region
        .get_mut(&vec![1])
        .unwrap()
        .iter_mut()
        .find(|row| row.variable == variable)
        .unwrap()
        .ty = original_type;

    let mut stopped_statements = vec![declaration, loop_stmt];
    let stopped_before = stopped_statements.clone();
    let mut stopped_count = stopped_statements.len();
    let mut stopped_budget = Budget::new(Limits {
        ir_items: 0,
        analysis_steps: u64::MAX,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    });
    assert!(matches!(
        prune_proved_iterator_ancestor_declarations(
            &mut stopped_statements,
            &mut stopped_count,
            &consumers,
            &context.declarations,
            &context.names,
            &mut stopped_budget,
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::IrItems,
            at: Some(33),
            ..
        })
    ));
    assert_eq!(stopped_count, 2);
    assert_eq!(stopped_statements, stopped_before);

    let mut deadline_tree = vec![
        iterator_blank_declaration("local5", 33),
        iterator_foreach_ast(42, 33),
    ];
    let deadline_before = deadline_tree.clone();
    let mut deadline_count = deadline_tree.len();
    let mut limits = child_array_test_budget().limits().clone();
    limits.elapsed_millis = 0;
    let mut deadline_budget = Budget::new(limits);
    assert!(matches!(
        prune_proved_iterator_ancestor_declarations(
            &mut deadline_tree,
            &mut deadline_count,
            &consumers,
            &context.declarations,
            &context.names,
            &mut deadline_budget,
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
            at: Some(42),
            ..
        })
    ));
    assert_eq!(deadline_count, 2);
    assert_eq!(deadline_tree, deadline_before);

    // Cancel on the final charged operation (the pre-remove shift charge). The following
    // poll must stop before Vec::remove publishes any mutation.
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Debug)]
    struct CancelOnCharge {
        token: jarde_reader::budget::CancellationToken,
        charges: AtomicUsize,
        cancel_at: usize,
    }
    impl LedgerObserver for CancelOnCharge {
        fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
            if matches!(site, LedgerSite::Charge(_))
                && self.charges.fetch_add(1, Ordering::SeqCst) + 1 == self.cancel_at
            {
                self.token.cancel();
            }
        }
        fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
    }
    let mut measure_tree = vec![
        iterator_blank_declaration("local5", 33),
        iterator_foreach_ast(42, 33),
    ];
    let mut measure_count = measure_tree.len();
    let mut measured = child_array_test_budget();
    let observer = Arc::new(CancelOnCharge {
        token: jarde_reader::budget::CancellationToken::new(),
        charges: AtomicUsize::new(0),
        cancel_at: usize::MAX,
    });
    measured.with_ledger(
        OperationLedger::new(&measured).with_observer(observer.clone()),
        UsageOwner::Methods,
    );
    prune_proved_iterator_ancestor_declarations(
        &mut measure_tree,
        &mut measure_count,
        &consumers,
        &context.declarations,
        &context.names,
        &mut measured,
    )
    .expect("measure completed removal");
    let charges = observer.charges.load(Ordering::SeqCst);
    assert!(charges > 1);
    let token = jarde_reader::budget::CancellationToken::new();
    let cancel_observer = Arc::new(CancelOnCharge {
        token: token.clone(),
        charges: AtomicUsize::new(0),
        cancel_at: charges,
    });
    let mut cancel_tree = vec![
        iterator_blank_declaration("local5", 33),
        iterator_foreach_ast(42, 33),
    ];
    let cancel_before = cancel_tree.clone();
    let mut cancel_count = cancel_tree.len();
    let mut cancel_budget =
        Budget::with_cancellation_token(child_array_test_budget().limits().clone(), token);
    cancel_budget.with_ledger(
        OperationLedger::new(&cancel_budget).with_observer(cancel_observer),
        UsageOwner::Methods,
    );
    assert!(matches!(
        prune_proved_iterator_ancestor_declarations(
            &mut cancel_tree,
            &mut cancel_count,
            &consumers,
            &context.declarations,
            &context.names,
            &mut cancel_budget,
        ),
        Err(StopReason::Cancelled { at: Some(33) })
    ));
    assert_eq!(cancel_count, 2);
    assert_eq!(cancel_tree, cancel_before);
}

#[test]
fn ancestor_iterator_cleanup_closes_the_complete_physical_local_variable() {
    use jarde_reader::budget::{Budget, Limits};

    let context = iterator_test_context(
        HOISTED_ITERATOR_CLASS,
        "test",
        HOISTED_ITERATOR_DESCRIPTOR,
        8,
    );
    let ir = context.analysis.ir();
    let code = ir.code().expect("fixture method code");
    let operations = Operations::of(code, ir.constant_pool());
    let variable = context
        .reuse
        .variable_at(5, 33)
        .expect("iterator local identity");
    assert_eq!(context.reuse.variable_at(5, 35), Some(variable));
    assert_eq!(context.reuse.variable_at(5, 45), Some(variable));

    let mut budget = child_array_test_budget();
    assert!(
        iterator_variable_accesses_closed(
            code,
            &operations,
            &context.reuse,
            variable,
            [33, 35, 45],
            &mut budget,
            42,
        )
        .expect("complete physical access scan")
    );

    let mut wrong_anchors = child_array_test_budget();
    assert!(
        !iterator_variable_accesses_closed(
            code,
            &operations,
            &context.reuse,
            variable,
            [33, 45, 35],
            &mut wrong_anchors,
            42,
        )
        .expect("mismatched accesses are optional proof failure")
    );

    // Removing one decoded instruction leaves the reader-owned operand stream out of lockstep.
    // Operations is rebuilt through its public construction path; the gate must refuse it.
    let mut incomplete_code = code.clone();
    incomplete_code
        .instructions
        .retain(|instruction| instruction.bci != 35);
    let incomplete_operations = Operations::of(&incomplete_code, ir.constant_pool());
    let mut missing_operation_budget = child_array_test_budget();
    assert!(
        !iterator_variable_accesses_closed(
            code,
            &incomplete_operations,
            &context.reuse,
            variable,
            [33, 35, 45],
            &mut missing_operation_budget,
            42,
        )
        .expect("a missing decoded operation is optional proof failure")
    );

    let mut incomplete_budget = child_array_test_budget();
    assert!(
        !iterator_variable_accesses_closed(
            &incomplete_code,
            &incomplete_operations,
            &context.reuse,
            variable,
            [33, 35, 45],
            &mut incomplete_budget,
            42,
        )
        .expect("misaligned physical facts are optional proof failure")
    );

    let mut stopped = Budget::new(Limits {
        analysis_steps: 0,
        elapsed_millis: u64::MAX,
        ..Limits::default()
    });
    assert!(matches!(
        iterator_variable_accesses_closed(
            code,
            &operations,
            &context.reuse,
            variable,
            [33, 35, 45],
            &mut stopped,
            42,
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            at: Some(42),
            ..
        })
    ));
}

#[test]
fn iterator_declaration_gate_uses_real_local_owner_and_refuses_incomplete_facts() {
    let mut context = iterator_test_context(
        HOISTED_ITERATOR_CLASS,
        "test",
        HOISTED_ITERATOR_DESCRIPTOR,
        8,
    );
    let variable = context
        .reuse
        .variable_at(5, 33)
        .expect("init local identity");
    assert_eq!(context.reuse.variable_at(5, 35), Some(variable));
    assert_eq!(context.reuse.variable_at(5, 45), Some(variable));
    assert_eq!(context.names.text(variable), Some("local5"));
    assert_eq!(
        context.declarations.placements.get(&variable),
        Some(&DeclarationPlacement::Elevated { owner: vec![1] })
    );
    let planned = context
        .declarations
        .at_region
        .get(&vec![1])
        .expect("the real planner emits the elevated owner row");
    assert_eq!(
        planned
            .iter()
            .filter(|entry| entry.variable == variable && entry.at == 33)
            .count(),
        1
    );

    let declared = BTreeSet::from([variable]);
    let row = iterator_blank_declaration("local5", 33);
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &declared,
            std::slice::from_ref(&row),
            &[1, 1],
            &mut budget,
        )
        .unwrap(),
        Some((Some(0), false)),
        "a matching row in the active statement list has only its local index returned"
    );
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &declared,
            &[],
            &[1, 1],
            &mut budget,
        )
        .unwrap(),
        Some((None, true)),
        "the exact elevated row can be visible in an ancestor list"
    );

    let saved_owner_rows = context
        .declarations
        .at_region
        .remove(&vec![1])
        .expect("actual owner rows can be withheld for this probe");
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &declared,
            &[],
            &[1, 1],
            &mut budget,
        )
        .unwrap(),
        None,
        "missing actual owner row is not inferred from the placement alone"
    );
    context
        .declarations
        .at_region
        .insert(vec![1], saved_owner_rows);

    let saved_placement = context
        .declarations
        .placements
        .insert(
            variable,
            DeclarationPlacement::Incomplete { owner: vec![1] },
        )
        .expect("the actual planner had an owner placement");
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &declared,
            &[],
            &[1, 1],
            &mut budget,
        )
        .unwrap(),
        None,
        "incomplete ownership is not completed from the visible path"
    );
    context
        .declarations
        .placements
        .insert(variable, saved_placement);

    let saved_type = {
        let owner_rows = context.declarations.at_region.get_mut(&vec![1]).unwrap();
        let typed_row = owner_rows
            .iter_mut()
            .find(|entry| entry.variable == variable && entry.at == 33)
            .expect("the actual declaration anchor");
        std::mem::replace(&mut typed_row.ty, Type::Int)
    };
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &declared,
            &[],
            &[1, 1],
            &mut budget,
        )
        .unwrap(),
        None,
        "an owner anchor with a non-Iterator type is not sufficient"
    );
    context
        .declarations
        .at_region
        .get_mut(&vec![1])
        .unwrap()
        .iter_mut()
        .find(|entry| entry.variable == variable && entry.at == 33)
        .unwrap()
        .ty = saved_type;
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &BTreeSet::new(),
            &[],
            &[1, 1],
            &mut budget,
        )
        .unwrap(),
        None,
        "a planned owner is insufficient if the declaration was not emitted"
    );
    let mut budget = child_array_test_budget();
    assert_eq!(
        call_iterator_declaration_gate(
            &context,
            &context.declarations,
            &declared,
            &[],
            &[2],
            &mut budget,
        )
        .unwrap(),
        None,
        "the owner path must be visible from the actual loop path"
    );

    let mut limits = child_array_test_budget().limits().clone();
    limits.analysis_steps = 1;
    let mut stopped = Budget::new(limits);
    let stop = call_iterator_declaration_gate(
        &context,
        &context.declarations,
        &declared,
        &[],
        &[1, 1],
        &mut stopped,
    )
    .unwrap_err();
    assert!(
        matches!(
            stop,
            StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                at: Some(35),
                ..
            }
        ),
        "the second real local identity check owns the Stop: {stop:?}"
    );
    eprintln!(
        "[iterator-owner-stop] usage={} stop={stop:?}",
        stopped.usage().analysis_steps
    );
}

#[test]
fn iterator_declaration_gate_requires_catch_certificate_for_unplaced_init_row() {
    let context = iterator_test_context(
        ORDINARY_TRY_LIST_CLASS,
        "handled",
        "(Ljava/util/List;Ljava/util/List;)V",
        8,
    );
    let ir = context.analysis.ir();
    let code = ir.code().expect("ordinary try method bytecode");
    let operations = Operations::of(code, ir.constant_pool());
    let init_call_bci = operations
        .iter()
        .find_map(|(bci, operation)| match operation {
            Operation::Invoke(target)
                if target.name() == "iterator"
                    && target.descriptor() == "()Ljava/util/Iterator;" =>
            {
                Some(*bci)
            }
            _ => None,
        })
        .expect("the protected loop calls iterator()");
    let (slot, init_store_bci, _) = iterator_source_store(&context.analysis);
    let [test_load_bci, next_load_bci] =
        iterator_receiver_load_pair(&context.analysis, &["hasNext", "next"]);
    let ssa = context.analysis.ir().ssa().expect("fixture SSA");
    let has_next_bci = operations
        .iter()
        .find_map(|(bci, operation)| match operation {
            Operation::Invoke(target) if target.name() == "hasNext" => Some(*bci),
            _ => None,
        })
        .expect("the protected loop calls hasNext()");
    let has_next_block = ssa
        .effects()
        .instructions()
        .iter()
        .find(|effect| effect.bci() == has_next_bci)
        .expect("hasNext has a physical effect record")
        .block();
    fn find_loop_path(
        region: &Region,
        path: &[u32],
        test_block: &CanonicalBlockId,
    ) -> Option<Vec<u32>> {
        if matches!(region, Region::Loop { tests, .. }
            if tests.iter().any(|(block, _, _)| block == test_block))
        {
            return Some(path.to_vec());
        }
        let child_count = match region {
            Region::Sequence { regions } | Region::Loop { body: regions, .. } => regions.len(),
            Region::If { .. } | Region::CompoundIf { .. } => 2,
            Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => groups.len(),
            Region::Try { catches, .. } => catches.len().saturating_add(1),
            Region::Guard {
                body, finally_body, ..
            } => body.is_some() as usize + finally_body.is_some() as usize,
            _ => 0,
        };
        for child_index in 0..child_count {
            if let Some(child_region) = child_region_at(region, child_index)
                && let Some(found) = find_loop_path(
                    child_region,
                    &child(path, u32::try_from(child_index).ok()?),
                    test_block,
                )
            {
                return Some(found);
            }
        }
        None
    }
    let actual_path = context
        .regions
        .iter()
        .enumerate()
        .find_map(|(index, region)| {
            find_loop_path(region, &[u32::try_from(index).ok()?], has_next_block)
        })
        .expect("the hasNext test belongs to one recovered loop path");
    let mut instructions = BTreeMap::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            instructions.insert(instruction.bci(), instruction);
        }
    }
    assert!(
        named_catch_slot_for_protected_path(
            &context.regions,
            &actual_path,
            slot,
            crate::types::locals::CatchSlotLookup {
                operations: &operations,
                instructions: &instructions,
                ssa,
            },
            &mut child_array_test_budget(),
            has_next_bci,
        )
        .expect("the bounded typed-catch owner check completes")
    );
    let variable = context
        .reuse
        .variable_at(slot, init_store_bci)
        .expect("the self-owned iterator store has one source lifetime");
    assert_eq!(
        context.reuse.variable_at(slot, test_load_bci),
        Some(variable)
    );
    assert_eq!(
        context.reuse.variable_at(slot, next_load_bci),
        Some(variable)
    );
    let iterator_name = context
        .names
        .text(variable)
        .expect("the loop iterator has a Java source name")
        .to_owned();
    let path = vec![7, 0, 2];
    let receiver = Expr::direct(ExprKind::Local("input".to_owned()), init_call_bci);
    let iterator_call = Expr::direct(
        ExprKind::Call {
            receiver: Some(Box::new(receiver)),
            name: "iterator".to_owned(),
            args: Vec::new(),
        },
        init_call_bci,
    )
    .presenting(Type::Reference("java.util.Iterator".to_owned()));
    let init_row = Stmt::new(
        StmtKind::Declare {
            ty: Type::Reference("java.util.Iterator".to_owned()),
            source_type_name: None,
            name: iterator_name.clone(),
            value: Some(iterator_call),
        },
        OriginSet::new(Origin::direct(init_store_bci)),
    );
    let declared = BTreeSet::from([variable]);
    let check = |declarations: &Declarations,
                 declared: &BTreeSet<LocalVariable>,
                 row: &Stmt,
                 owner_path: &[u32],
                 call_bci: u32,
                 named_catch_slot: bool| {
        iterator_declaration_for_loop(
            IteratorDeclEnv {
                declarations,
                declared,
                names: &context.names,
                reuse: &context.reuse,
            },
            IteratorLoopCandidate {
                statements: std::slice::from_ref(row),
                path: owner_path,
                iterator_name: &iterator_name,
                slot,
                named_catch_slot,
                init_index: 0,
                init_call_bci: call_bci,
                access_bcis: [init_store_bci, test_load_bci, next_load_bci],
                init_store_bci,
            },
            &mut child_array_test_budget(),
        )
    };
    assert_eq!(
        check(
            &Declarations::default(),
            &declared,
            &init_row,
            &path,
            init_call_bci,
            true,
        )
        .expect("the exact catch-reserved initialization completes"),
        Some((None, true)),
        "only a typed-catch-certified exact initialized row bypasses missing placement"
    );
    assert_eq!(
        check(
            &Declarations::default(),
            &declared,
            &init_row,
            &path,
            init_call_bci,
            false,
        )
        .expect("an ordinary missing placement is a conservative refusal"),
        None,
        "the exception stays limited to an independently proved catch slot"
    );

    let mut wrong_store = init_row.clone();
    wrong_store.origin = OriginSet::new(Origin::direct(init_store_bci + 1));
    assert_eq!(
        check(
            &context.declarations,
            &declared,
            &wrong_store,
            &path,
            init_call_bci,
            true,
        )
        .expect("a changed store origin is a conservative refusal"),
        None
    );
    assert_eq!(
        check(
            &context.declarations,
            &declared,
            &init_row,
            &path,
            init_call_bci + 1,
            true,
        )
        .expect("a changed iterator call origin is a conservative refusal"),
        None
    );
    assert_eq!(
        check(
            &context.declarations,
            &BTreeSet::new(),
            &init_row,
            &path,
            init_call_bci,
            true,
        )
        .expect("a missing declared identity is a conservative refusal"),
        None
    );
    let mut wrong_owner = Declarations::default();
    wrong_owner.placements.insert(
        variable,
        DeclarationPlacement::Local {
            owner: vec![u32::MAX],
        },
    );
    assert_eq!(
        check(
            &wrong_owner,
            &declared,
            &init_row,
            &path,
            init_call_bci,
            true
        )
        .expect("a different planned lexical owner is a conservative refusal"),
        None
    );
}

#[test]
fn iterator_declaration_gate_rejects_real_split_slot_identity_changes() {
    let context = iterator_test_context(SCOPE_REUSE_CLASS, "reuse", "(ZI)I", 8);
    let first = context.reuse.variable_at(3, 8).expect("then-arm local");
    let second = context.reuse.variable_at(3, 17).expect("else-arm local");
    assert_ne!(
        first, second,
        "the fixture's slot 3 has two real debug-local lifetimes"
    );
    let declared = BTreeSet::from([first]);
    let mut budget = child_array_test_budget();
    assert_eq!(
        iterator_declaration_for_loop(
            IteratorDeclEnv {
                declarations: &context.declarations,
                declared: &declared,
                names: &context.names,
                reuse: &context.reuse,
            },
            IteratorLoopCandidate {
                statements: &[],
                path: &[],
                iterator_name: context.names.text(first).expect("first split-local name"),
                slot: 3,
                named_catch_slot: false,
                init_index: 0,
                init_call_bci: 0,
                access_bcis: [8, 17, 8],
                init_store_bci: 7,
            },
            &mut budget,
        )
        .unwrap(),
        None,
        "same slot with different source-lifetime identities cannot prove one iterator local"
    );
}

#[test]
fn iterator_phi_gate_counts_real_duplicate_inputs_and_ignores_unrelated_phi() {
    let context = iterator_test_context(
        HOISTED_ITERATOR_CLASS,
        "test",
        HOISTED_ITERATOR_DESCRIPTOR,
        8,
    );
    let ssa = context.analysis.ir().ssa().expect("actual fixture SSA");
    let iterator = iterator_init_value(ssa, 33, 5);
    let body_block_uses = ssa
        .value(iterator)
        .uses()
        .iter()
        .filter(|use_| use_.bci().is_none() && use_.block().bci() == 97)
        .count();
    assert_eq!(
        body_block_uses, 3,
        "three actual None-use occurrences at block 97"
    );
    let header_phi = ssa
        .phis()
        .iter()
        .find(|phi| {
            phi.slot() == Slot::Local(5)
                && phi.inputs().contains(&PhiInput::Value(iterator))
                && phi.inputs().contains(&PhiInput::Itself)
        })
        .expect("the actual loop-header phi retains its self backedge");
    assert_eq!(
        header_phi
            .inputs()
            .iter()
            .filter(|input| **input == PhiInput::Value(iterator))
            .count(),
        1
    );
    let matching = ssa
        .phis()
        .iter()
        .find(|phi| phi.block().bci() == 97 && phi.inputs().contains(&PhiInput::Value(iterator)))
        .expect("actual block-97 iterator phi");
    assert_eq!(
        matching
            .inputs()
            .iter()
            .filter(|input| **input == PhiInput::Value(iterator))
            .count(),
        3,
        "the three operands are counted as occurrences, not a set"
    );
    let unrelated = ssa
        .phis()
        .iter()
        .find(|phi| {
            phi.block().bci() == 97
                && phi.slot() == Slot::Local(6)
                && phi
                    .inputs()
                    .iter()
                    .all(|input| *input != PhiInput::Value(iterator))
        })
        .expect("the same block has a phi for the unrelated element local");
    assert!(ssa.value(unrelated.value()).uses().is_empty());
    assert!(ssa.value(unrelated.value()).replaced_by().is_some());

    let mut budget = child_array_test_budget();
    assert!(iterator_phi_use_ownership(ssa, iterator, [35, 45], &mut budget).unwrap());
    let mut budget = child_array_test_budget();
    assert!(
        !iterator_phi_use_ownership(ssa, iterator, [35, 44], &mut budget).unwrap(),
        "a real load outside the supplied exact allowed-load set is rejected"
    );
    let mut limits = child_array_test_budget().limits().clone();
    limits.analysis_steps = 1;
    let mut stopped = Budget::new(limits);
    let stop = iterator_phi_use_ownership(ssa, iterator, [35, 45], &mut stopped).unwrap_err();
    assert!(
        matches!(
            stop,
            StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                at: Some(35),
                ..
            }
        ),
        "the initial real iterator use owns the Stop: {stop:?}"
    );
    eprintln!(
        "[iterator-phi-stop] usage={} stop={stop:?}",
        stopped.usage().analysis_steps
    );
}

#[test]
fn protected_iterator_phi_gate_accepts_only_terminal_dead_mixed_local_phi() {
    let context = iterator_test_context(
        ORDINARY_TRY_LIST_CLASS,
        "handled",
        "(Ljava/util/List;Ljava/util/List;)V",
        8,
    );
    let ssa = context
        .analysis
        .ir()
        .ssa()
        .expect("ordinary try fixture SSA");
    let (slot, _, iterator) = iterator_source_store(&context.analysis);
    let [has_next_load, next_load] =
        iterator_receiver_load_pair(&context.analysis, &["hasNext", "next"]);
    let dead_mixed = ssa
        .phis()
        .iter()
        .find(|phi| {
            phi.slot() == Slot::Local(slot)
                && phi.inputs().contains(&PhiInput::Value(iterator))
                && phi
                    .inputs()
                    .iter()
                    .any(|input| matches!(input, PhiInput::Value(value) if *value != iterator))
                && ssa.value(phi.value()).replaced_by().is_none()
                && ssa.value(phi.value()).uses().is_empty()
        })
        .expect("the protected try has one terminal mixed continuation phi");
    assert!(is_terminal_mixed_iterator_phi(
        dead_mixed.slot() == Slot::Local(slot),
        ssa.value(dead_mixed.value()).replaced_by(),
        !ssa.value(dead_mixed.value()).uses().is_empty(),
        dead_mixed
            .inputs()
            .iter()
            .any(|input| matches!(input, PhiInput::Value(value) if *value != iterator),),
    ));
    assert!(
        !is_terminal_mixed_iterator_phi(
            dead_mixed.slot() == Slot::Local(slot),
            ssa.value(dead_mixed.value()).replaced_by(),
            true, // mutate the observed dead output into a live output
            dead_mixed
                .inputs()
                .iter()
                .any(|input| matches!(input, PhiInput::Value(value) if *value != iterator),),
        ),
        "a live catch/continuation phi must not be excused"
    );

    let mut budget = child_array_test_budget();
    assert!(
        iterator_phi_use_ownership_with_terminal_phi(
            ssa,
            iterator,
            [has_next_load, next_load],
            Some(slot),
            &mut budget,
        )
        .unwrap()
    );
    let mut budget = child_array_test_budget();
    assert!(
        !iterator_phi_use_ownership(ssa, iterator, [has_next_load, next_load], &mut budget)
            .unwrap(),
        "the historical no-handler gate keeps rejecting the mixed phi"
    );
}

const HOISTED_ITERATOR_PHI_CONTROLS_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-hoisted-iterator/HoistedIteratorPhiControls.class"
);
const ORDINARY_TRY_LIST_CLASS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/cf11-ordinary-try-list-generic/UpstreamNestedLoops.class"
);

fn iterator_source_store(analysis: &jarde_jvm::method_ir::MethodIrAnalysis) -> (u16, u32, ValueId) {
    let ir = analysis.ir();
    let ssa = ir.ssa().expect("control method SSA");
    let code = ir.code().expect("control method bytecode");
    let operations = Operations::of(code, ir.constant_pool());
    let iterator_call = operations
        .iter()
        .find_map(|(bci, operation)| match operation {
            Operation::Invoke(target)
                if target.name() == "iterator"
                    && target.descriptor() == "()Ljava/util/Iterator;" =>
            {
                Some(*bci)
            }
            _ => None,
        })
        .expect("control method has an iterator() invocation");
    let block = ssa
        .blocks()
        .iter()
        .find(|block| {
            block
                .instructions()
                .iter()
                .any(|instruction| instruction.bci() == iterator_call)
        })
        .expect("iterator() invocation has an SSA block");
    let call_index = block
        .instructions()
        .iter()
        .position(|instruction| instruction.bci() == iterator_call)
        .expect("iterator() invocation is in its block");
    let (store, slot, value) = block.instructions()[call_index + 1..]
        .iter()
        .find_map(|instruction| {
            let Some(Operation::Store { slot }) = operations.get(instruction.bci()) else {
                return None;
            };
            instruction.writes().iter().find_map(|(written, value)| {
                (*written == Slot::Local(*slot)).then_some((instruction, *slot, *value))
            })
        })
        .expect("iterator() result is stored in a local after the call");
    (slot, store.bci(), value)
}

fn iterator_source_load_bcis(
    analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
    source: ValueId,
) -> Vec<u32> {
    let ir = analysis.ir();
    let ssa = ir.ssa().expect("control method SSA");
    let code = ir.code().expect("control method bytecode");
    let operations = Operations::of(code, ir.constant_pool());
    let mut loads = BTreeSet::new();
    for use_ in ssa.value(source).uses() {
        if let Some(bci) = use_.bci() {
            assert!(
                matches!(operations.get(bci), Some(Operation::Load { .. })),
                "the source value's physical use at BCI {bci} is a decoded local load"
            );
            loads.insert(bci);
        }
    }
    loads.into_iter().collect()
}

fn iterator_receiver_load_pair(
    analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
    receiver_calls: &[&str],
) -> [u32; 2] {
    let ir = analysis.ir();
    let ssa = ir.ssa().expect("control method SSA");
    let code = ir.code().expect("control method bytecode");
    let operations = Operations::of(code, ir.constant_pool());
    let mut loads = BTreeSet::new();
    for (bci, operation) in operations.iter() {
        let Operation::Invoke(target) = operation else {
            continue;
        };
        if !receiver_calls.contains(&target.name()) {
            continue;
        }
        let block = ssa
            .blocks()
            .iter()
            .find(|block| {
                block
                    .instructions()
                    .iter()
                    .any(|instruction| instruction.bci() == *bci)
            })
            .expect("receiver invocation has an SSA block");
        let call_index = block
            .instructions()
            .iter()
            .position(|instruction| instruction.bci() == *bci)
            .expect("receiver invocation is in its block");
        let load = block
            .instructions()
            .get(
                call_index
                    .checked_sub(1)
                    .expect("receiver call has a preceding load"),
            )
            .expect("receiver load instruction");
        assert!(
            matches!(operations.get(load.bci()), Some(Operation::Load { .. })),
            "the receiver of {} at BCI {bci} is loaded immediately before invocation",
            target.name()
        );
        loads.insert(load.bci());
    }
    let loads: Vec<_> = loads.into_iter().collect();
    match loads.as_slice() {
        [one] => [*one, *one],
        [first, second] => [*first, *second],
        _ => panic!("expected one or two real receiver loads, got {loads:?}"),
    }
}

fn phi_has_value(inputs: &[PhiInput], value: ValueId) -> bool {
    inputs
        .iter()
        .any(|input| matches!(input, PhiInput::Value(input_value) if *input_value == value))
}

#[test]
fn mixed_iterator_real_phi_is_live_and_fails_the_production_use_gate() {
    let (analysis, _) = analyze_test_method(
        HOISTED_ITERATOR_PHI_CONTROLS_CLASS,
        "mixedIterator",
        "(Ljava/util/List;Ljava/util/List;Z)I",
        8,
    );
    let ssa = analysis.ir().ssa().expect("mixed control SSA");
    let (slot, _store_bci, source) = iterator_source_store(&analysis);
    let mixed_phi = ssa
        .phis()
        .iter()
        .find(|phi| {
            phi.slot() == Slot::Local(slot)
                && phi_has_value(phi.inputs(), source)
                && phi
                    .inputs()
                    .iter()
                    .any(|input| matches!(input, PhiInput::Value(value) if *value != source))
        })
        .expect("the same local's merge phi has the original and alternate iterator values");
    let mixed_value = ssa.value(mixed_phi.value());
    assert!(
        mixed_value.replaced_by().is_none(),
        "the mixed phi is not replaced"
    );
    assert!(
        !mixed_value.uses().is_empty(),
        "the mixed phi is live at loop reads"
    );
    assert!(iterator_source_load_bcis(&analysis, source).is_empty());
    assert!(
        ssa.value(source)
            .uses()
            .iter()
            .any(|use_| { use_.bci().is_none() && use_.block() == mixed_phi.block() })
    );

    eprintln!(
        "[iterator-mixed-refusal] source={source:?} phi={mixed_phi:?} uses={:?}",
        mixed_value.uses()
    );
    let context = iterator_test_context(
        HOISTED_ITERATOR_PHI_CONTROLS_CLASS,
        "mixedIterator",
        "(Ljava/util/List;Ljava/util/List;Z)I",
        8,
    );
    let ir = context.analysis.ir();
    let code = ir.code().expect("mixed control method code");
    let operations = Operations::of(code, ir.constant_pool());
    let (slot, initial_store, _) = iterator_source_store(&context.analysis);
    let variable = context
        .reuse
        .variable_at(slot, initial_store)
        .expect("the first iterator store has a physical LocalVariable");
    let mut stores = 0usize;
    for (bci, operation) in operations.iter() {
        if let Operation::Store {
            slot: operation_slot,
        } = operation
            && *operation_slot == slot
            && context.reuse.variable_at(slot, *bci) == Some(variable)
        {
            stores += 1;
        }
    }
    assert_eq!(
        stores, 2,
        "both branch writes share the actual local identity"
    );
    let mixed_loads = iterator_receiver_load_pair(&context.analysis, &["hasNext", "next"]);
    assert_ne!(mixed_loads[0], mixed_loads[1]);
    let mut physical_budget = child_array_test_budget();
    assert!(
        !iterator_variable_accesses_closed(
            code,
            &operations,
            &context.reuse,
            variable,
            [initial_store, mixed_loads[0], mixed_loads[1]],
            &mut physical_budget,
            initial_store,
        )
        .expect("the extra same-variable write is an optional refusal")
    );

    // This legal for-loop local has exactly one store and two physical reads before iinc.
    // Matching all three expected BCIs ensures the refusal comes from `iinc` itself.
    let counted = iterator_test_context(
        include_bytes!(
            "../../../../../tests/fixtures/java8/cf11-for-condition/ForConditionReads.class"
        ),
        "sumWithArrayLength",
        "([I)I",
        8,
    );
    let counted_ir = counted.analysis.ir();
    let counted_code = counted_ir.code().expect("for-condition fixture code");
    let counted_operations = Operations::of(counted_code, counted_ir.constant_pool());
    let (increment_bci, increment_slot) = counted_operations
        .iter()
        .find_map(|(bci, operation)| match operation {
            Operation::Increment { slot, .. } => Some((*bci, *slot)),
            _ => None,
        })
        .expect("sumWithArrayLength has the loop-counter iinc");
    let counted_variable = counted
        .reuse
        .variable_at(increment_slot, increment_bci)
        .expect("the loop counter increment has a LocalVariable identity");
    let mut stores = Vec::new();
    let mut loads = Vec::new();
    for (bci, operation) in counted_operations.iter() {
        let same_variable =
            counted.reuse.variable_at(increment_slot, *bci) == Some(counted_variable);
        if !same_variable {
            continue;
        }
        match operation {
            Operation::Store { slot } if *slot == increment_slot => stores.push(*bci),
            Operation::Load { slot } if *slot == increment_slot => loads.push(*bci),
            _ => {}
        }
    }
    assert_eq!(
        stores.len(),
        1,
        "the loop counter has one physical init store"
    );
    assert_eq!(loads.len(), 2, "the loop counter has two physical reads");
    let mut counted_budget = child_array_test_budget();
    assert!(
        !iterator_variable_accesses_closed(
            counted_code,
            &counted_operations,
            &counted.reuse,
            counted_variable,
            [stores[0], loads[0], loads[1]],
            &mut counted_budget,
            increment_bci,
        )
        .expect("the exact three access anchors plus iinc refuse cleanup")
    );

    let allowed = iterator_receiver_load_pair(&analysis, &["hasNext", "next"]);
    assert_ne!(
        allowed[0], allowed[1],
        "both real receiver loads are present"
    );
    let mut budget = child_array_test_budget();
    assert!(
        !iterator_phi_use_ownership(ssa, source, allowed, &mut budget).unwrap(),
        "after allowing actual hasNext/next loads, the real live unreplaced same-local phi is refused"
    );
    let mut budget = child_array_test_budget();
    assert!(
        !iterator_phi_use_ownership_with_terminal_phi(
            ssa,
            source,
            allowed,
            Some(slot),
            &mut budget,
        )
        .unwrap(),
        "the protected-only exception must still reject this real live mixed phi"
    );
}

#[test]
fn alias_branch_phi_does_not_expand_the_exact_value_reader_allowlist() {
    let (analysis, _) = analyze_test_method(
        HOISTED_ITERATOR_PHI_CONTROLS_CLASS,
        "extraAliasConsumer",
        "(Ljava/util/List;Ljava/util/List;Z)Z",
        8,
    );
    let ssa = analysis.ir().ssa().expect("alias control SSA");
    let (source_slot, _store_bci, source) = iterator_source_store(&analysis);
    let alias_phi = ssa
        .phis()
        .iter()
        .find(|phi| {
            matches!(phi.slot(), Slot::Local(slot) if slot != source_slot)
                && ssa.value(phi.value()).replaced_by().is_none()
                && !ssa.value(phi.value()).uses().is_empty()
        })
        .expect("the branch-written alias has a live phi in another local slot");
    assert!(
        alias_phi
            .inputs()
            .iter()
            .filter(|input| matches!(input, PhiInput::Value(_)))
            .count()
            >= 2,
        "both branch definitions reach the alias phi"
    );
    let source_loads = iterator_source_load_bcis(&analysis, source);
    eprintln!(
        "[iterator-alias-refusal] source={source:?} source_loads={source_loads:?} alias_phi={alias_phi:?}"
    );
    assert_eq!(
        source_loads.len(),
        1,
        "the original value has one physical alias-copy load"
    );
    let allowed = iterator_receiver_load_pair(&analysis, &["hasNext"]);
    assert_eq!(
        allowed[0], allowed[1],
        "one real hasNext receiver load fills the fixed pair"
    );
    assert!(
        !allowed.contains(&source_loads[0]),
        "the alias-copy load is an additional source-value consumer, not a hasNext receiver load"
    );
    assert!(
        ssa.value(source)
            .uses()
            .iter()
            .any(|use_| use_.bci() == Some(source_loads[0])),
        "the extra physical consumer is the real source use"
    );

    let mut budget = child_array_test_budget();
    assert!(
        !iterator_phi_use_ownership(ssa, source, allowed, &mut budget).unwrap(),
        "the source use at the alias-copy Load is refused before any cross-slot phi aliasing"
    );
}

fn prove_own_grid(
    analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
    budget: &mut Budget,
) -> Result<ArrayInitializers, crate::stop::StopReason> {
    let ir = analysis.ir();
    let ssa = ir.ssa().expect("SSA");
    let code = ir.code().expect("method code");
    let operations = Operations::of(code, ir.constant_pool());
    let chains = crate::concat::Plan::empty();
    let method = crate::facts::MethodFacts::new("ownGridDirect", "()[[LBase;", 0);
    let composition = crate::init::ArrayCompositionContext {
        chains: &chains,
        reserved: chains.owned(),
        member_targets: &[],
        method: &method,
        code,
    };
    ArrayInitializers::prove_with_composition(
        ssa,
        &operations,
        &field::Plan::empty(),
        Some(&composition),
        budget,
    )
}

fn build_own_grid(
    analysis: &jarde_jvm::method_ir::MethodIrAnalysis,
    physical_method: &jarde_reader::model::PhysicalMethodId,
    widenings: &[crate::report::ReferenceRelationInput],
    budget: &mut Budget,
    cancel_before_build: bool,
) -> Result<Program, crate::stop::StopReason> {
    let ir = analysis.ir();
    let canonical = ir.canonical().expect("canonical CFG");
    let ssa = ir.ssa().expect("SSA");
    let code = ir.code().expect("method code");
    let operations = Operations::of(code, ir.constant_pool());
    let fields = field::Plan::empty();
    let chains = crate::concat::Plan::empty();
    let method = crate::facts::MethodFacts::new("ownGridDirect", "()[[LBase;", 0);
    let mut arrays = ArrayInitializers::prove_with_composition(
        ssa,
        &operations,
        &fields,
        Some(&crate::init::ArrayCompositionContext {
            chains: &chains,
            reserved: chains.owned(),
            member_targets: &[],
            method: &method,
            code,
        }),
        budget,
    )?;
    let sites = crate::init::sites_after_array_composition(
        crate::init::SitesContext {
            ssa,
            operations: &operations,
            chains: &chains,
            reserved: chains.owned(),
            fields: &fields,
            member_targets: &[],
            method: &method,
            code,
        },
        &mut arrays,
        budget,
    )?;
    let regions = vec![crate::region::Region::Straight {
        blocks: canonical
            .blocks()
            .iter()
            .map(|block| block.id().clone())
            .collect(),
    }];
    let names = crate::names::NameTable::build(0, 0, &[]);
    let reuse = crate::reuse::Plan::default();
    let parameter_types = BTreeMap::new();
    let prologues = crate::init::Prologues::none();
    let enums = crate::enumswitch::Plan::empty();
    if cancel_before_build {
        budget.cancellation_token().cancel();
    }
    build(
        canonical,
        ssa,
        &operations,
        Inputs {
            code,
            pool: ir.constant_pool(),
            bootstrap: ir.bootstrap_methods(),
            profile: crate::pass::JAVA_8,
            type_switch: None,
            runtime_release: 8,
            parameters: 0,
            has_receiver: false,
            parameter_types: &parameter_types,
            return_type: return_type("()[[LBase;"),
            method_access_flags: Some(0x0009),
            debug_locals: &[],
            names: &names,
            reuse: &reuse,
            chains: &chains,
            field_copies: &FieldCopies::default(),
            members: None,
            member_inner_targets: &[],
            typed_functional_target: None,
            interface_super_calls: &[],
            reference_overload_calls: &[],
            reference_relations: widenings,
            declared_types: None,
            captured_outer_reads: &[],
            outer_super_calls: &[],
            direct_super_init_calls: &[],
            source_names: crate::names::SourceClassNames::default(),
            pool_spelled_members: false,
            physical_method: Some(physical_method),
            declaring_class: Some("Main"),
            direct_super_class: ir.direct_super_class(),
            direct_interfaces: ir.direct_interfaces(),
            class_methods: ir.class_methods(),
            class_fields: ir.class_fields(),
            class_attributes: ir.class_attributes(),
            bridge: None,
            sites: &sites,
            prologues: &prologues,
            fields: &fields,
            array_initializers: &arrays,
            enums: &enums,
            allow_array_constructor_method_references: false,
        },
        &regions,
        budget,
    )
}

fn loop_transfer_unprojected_fixture(
    name: &str,
) -> (
    jarde_jvm::method_ir::MethodIrAnalysis,
    crate::normal_flow::NormalFlowView,
    crate::region::Recovered,
    Program,
    guard::DeadLoopTransferHandler,
) {
    let class = include_bytes!(
        "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
    );
    let context = iterator_test_context(class, name, "([I)I", 8);
    let analysis = context.analysis;
    let ir = analysis.ir();
    let canonical = ir.canonical().expect("canonical CFG");
    let ssa = ir.ssa().expect("SSA");
    let code = ir.code().expect("method code");
    let operations = Operations::of(code, ir.constant_pool());
    let declaration = ir.declaration().unwrap();
    let mut budget = child_array_test_budget();
    let view = crate::normal_flow::NormalFlowView::build(canonical, &mut budget).unwrap();
    let chains = crate::concat::Plan::empty();
    let sites = crate::init::Sites::empty();
    let recovered = crate::region::recover(
        crate::region::RegionRecoveryInput {
            canonical,
            view: &view,
            ssa,
            operations: &operations,
            pool: ir.constant_pool(),
            chains: &chains,
            sites: &sites,
            code,
            method_synchronized: Some(false),
            return_is_boolean: false,
            profile: &crate::pass::JAVA_8,
            guarded_type_switch: None,
        },
        &mut budget,
    )
    .unwrap();
    let proof = guard::prove_dead_loop_transfer_handler(
        canonical,
        &view,
        ssa,
        &operations,
        code,
        &sites,
        &crate::pass::JAVA_8,
        &mut budget,
    )
    .unwrap()
    .unwrap();
    let fields = field::Plan::empty();
    let arrays = ArrayInitializers::prove(ssa, &operations, &fields, &mut budget).unwrap();
    let names = context.names;
    let reuse = context.reuse;
    let method = crate::facts::MethodFacts::new(name, "([I)I", 1).with_access_flags(0x0009);
    let parameter_types = method.parameter_types();
    let prologues = crate::init::Prologues::none();
    let enums = crate::enumswitch::Plan::empty();
    let debug = iterator_test_debug_locals(code);
    let program = build(
        canonical,
        ssa,
        &operations,
        Inputs {
            code,
            pool: ir.constant_pool(),
            bootstrap: ir.bootstrap_methods(),
            profile: crate::pass::JAVA_8,
            type_switch: None,
            runtime_release: 8,
            parameters: 1,
            has_receiver: false,
            parameter_types: &parameter_types,
            return_type: return_type("([I)I"),
            method_access_flags: Some(0x0009),
            debug_locals: &debug,
            names: &names,
            reuse: &reuse,
            chains: &chains,
            field_copies: &FieldCopies::default(),
            members: None,
            member_inner_targets: &[],
            typed_functional_target: None,
            interface_super_calls: &[],
            reference_overload_calls: &[],
            reference_relations: &[],
            declared_types: None,
            captured_outer_reads: &[],
            outer_super_calls: &[],
            direct_super_init_calls: &[],
            source_names: crate::names::SourceClassNames::default(),
            pool_spelled_members: false,
            physical_method: Some(declaration.identity()),
            declaring_class: Some("LoopTransferFinally"),
            direct_super_class: ir.direct_super_class(),
            direct_interfaces: ir.direct_interfaces(),
            class_methods: ir.class_methods(),
            class_fields: ir.class_fields(),
            class_attributes: ir.class_attributes(),
            bridge: None,
            sites: &sites,
            prologues: &prologues,
            fields: &fields,
            array_initializers: &arrays,
            enums: &enums,
            allow_array_constructor_method_references: false,
        },
        &recovered.regions,
        &mut budget,
    )
    .unwrap();
    (analysis, view, recovered, program, proof)
}

#[test]
fn loop_transfer_projection_checks_actual_ast_and_commits_both_owners_together() {
    for name in ["finContinue", "finBreak"] {
        let (_analysis, view, mut recovered, mut program, proof) =
            loop_transfer_unprojected_fixture(name);
        println!("{name}: actual preprojection Program {program:#?}");
        let original = (recovered.clone(), program.clone());
        assert!(!recovered.is_structured() && program.ragged);
        assert!(
            project_dead_loop_transfer_handler(
                &mut recovered,
                &mut program,
                &proof,
                &view,
                &mut child_array_test_budget()
            )
            .unwrap()
        );
        assert!(recovered.is_structured() && !program.ragged);
        assert_eq!(recovered.claimed.len(), 8);
        assert_eq!(program.statements + 1, original.1.statements);
        assert_eq!(recovered.regions.len() + 1, original.0.regions.len());
        let mut wrong = original.clone();
        let for_stmt = wrong
            .1
            .stmts
            .iter_mut()
            .find(|s| matches!(s.kind, StmtKind::For { .. }))
            .unwrap();
        for_stmt.origin = OriginSet::new(Origin::direct(10));
        let unchanged = wrong.clone();
        assert!(
            !project_dead_loop_transfer_handler(
                &mut wrong.0,
                &mut wrong.1,
                &proof,
                &view,
                &mut child_array_test_budget()
            )
            .unwrap()
        );
        assert_eq!(
            wrong, unchanged,
            "Region header10 cannot replace the actual For anchor13"
        );
        let mut competing = original.clone();
        competing
            .0
            .claimed
            .insert(view.index_of(&proof.handler).unwrap());
        let unchanged = competing.clone();
        assert!(
            !project_dead_loop_transfer_handler(
                &mut competing.0,
                &mut competing.1,
                &proof,
                &view,
                &mut child_array_test_budget()
            )
            .unwrap()
        );
        assert_eq!(
            competing, unchanged,
            "a competing owner leaves both original values intact"
        );
    }
}

#[test]
fn loop_transfer_projection_final_budget_and_cancel_keep_original_ast_and_regions() {
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use std::sync::Arc;
    #[derive(Debug)]
    struct CancelAfterFinalCharge(
        jarde_reader::budget::CancellationToken,
        std::sync::atomic::AtomicUsize,
    );
    impl LedgerObserver for CancelAfterFinalCharge {
        fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
            if matches!(site, LedgerSite::Charge(_))
                && self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1
            {
                self.0.cancel();
            }
        }
        fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
    }
    let (_analysis, view, recovered, program, proof) =
        loop_transfer_unprojected_fixture("finBreak");
    let original = (recovered, program);
    let mut limited = child_array_test_budget().limits().clone();
    limited.ir_items = 0;
    let mut budget = Budget::new(limited);
    let mut stopped = original.clone();
    assert!(matches!(
        project_dead_loop_transfer_handler(
            &mut stopped.0,
            &mut stopped.1,
            &proof,
            &view,
            &mut budget
        ),
        Err(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::IrItems,
            at: Some(site),
            ..
        }) if site == proof.handler.bci()
    ));
    assert_eq!(stopped, original);
    let steps = budget.usage().analysis_steps;
    assert!(steps > 0);
    assert_eq!(budget.usage().ir_items, 0);
    let token = jarde_reader::budget::CancellationToken::new();
    let mut budget =
        Budget::with_cancellation_token(child_array_test_budget().limits().clone(), token.clone());
    let ledger = OperationLedger::new(&budget).with_observer(Arc::new(CancelAfterFinalCharge(
        token,
        std::sync::atomic::AtomicUsize::new(0),
    )));
    budget.with_ledger(ledger, UsageOwner::Methods);
    assert!(matches!(
        project_dead_loop_transfer_handler(
            &mut stopped.0,
            &mut stopped.1,
            &proof,
            &view,
            &mut budget
        ),
        Err(StopReason::Cancelled { at: Some(site) }) if site == proof.handler.bci()
    ));
    assert_eq!(stopped, original);
    assert!(budget.usage().ir_items > 0);
    assert_eq!(budget.usage().analysis_steps, steps);
}

fn own_grid_code_variant(
    class: &[u8],
    mutate: impl FnOnce(&mut Vec<u8>, &[jarde_reader::classfile::CpEntryFacts]) -> Vec<u8>,
) -> Vec<u8> {
    use jarde_reader::classfile::{class_facts, method_code_facts};

    let mut budget = child_array_test_budget();
    let facts = class_facts(class, &mut budget).expect("direct fixture class facts");
    let method = facts
        .methods
        .iter()
        .find(|method| {
            method.name.raw().0 == b"ownGridDirect" && method.descriptor.raw().0 == b"()[[LBase;"
        })
        .expect("ownGridDirect declaration");
    let code_attribute = method
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .expect("ownGridDirect Code attribute");
    let code = method_code_facts(class, method, &mut budget).expect("ownGridDirect Code");
    let code_start = usize::try_from(code.code_span.start).expect("Code offset fits usize");
    let code_end = code_start + usize::try_from(code.code_span.length).expect("Code length");
    let content_start =
        usize::try_from(code_attribute.content_span.start).expect("Code attribute content offset");
    let content_end = content_start
        + usize::try_from(code_attribute.content_span.length).expect("Code attr length");
    let exception_count = u16::from_be_bytes(
        class[code_end..code_end + 2]
            .try_into()
            .expect("exception table count"),
    );
    let attribute_count = u16::from_be_bytes(
        class[code_end + 2..code_end + 4]
            .try_into()
            .expect("Code nested attribute count"),
    );
    assert_eq!(exception_count, 0, "ownGridDirect has no handlers");
    assert_eq!(attribute_count, 0, "ownGridDirect has no nested Code attrs");
    assert_eq!(
        code_end + 4,
        content_end,
        "Code body ends at its two counts"
    );

    let mut bytes = class[code_start..code_end].to_vec();
    let original_code_length = code_end - code_start;
    let replacement = mutate(&mut bytes, &facts.constant_pool);
    let delta = i64::try_from(replacement.len()).expect("replacement length")
        - i64::try_from(original_code_length).expect("old code length");
    let mut variant = class.to_vec();
    variant.splice(code_start..code_end, replacement.iter().copied());
    let content_length = i64::try_from(code_attribute.content_span.length)
        .expect("Code content length")
        .checked_add(delta)
        .expect("adjusted Code content length");
    let content_length = u32::try_from(content_length).expect("Code content length fits u4");
    variant[content_start + 4..content_start + 8].copy_from_slice(
        &u32::try_from(replacement.len())
            .expect("code length fits u4")
            .to_be_bytes(),
    );
    let attribute_start = usize::try_from(code_attribute.span.start).expect("Code attr offset");
    variant[attribute_start + 2..attribute_start + 6]
        .copy_from_slice(&content_length.to_be_bytes());
    variant
}

fn own_grid_index_reordered(class: &[u8]) -> Vec<u8> {
    own_grid_code_variant(class, |code, _| {
        assert_eq!(code.len(), 47);
        assert_eq!((code[5], code[26]), (0x03, 0x04));
        code[5] = 0x04;
        code[26] = 0x03;
        code.clone()
    })
}

fn own_grid_extra_reader(class: &[u8]) -> Vec<u8> {
    own_grid_code_variant(class, |code, _| {
        assert_eq!(code[23], 0x53, "first child element store is aastore");
        let mut replacement = code[..24].to_vec();
        replacement.extend([0x59, 0x57]); // dup; pop, preserving the retained child array.
        replacement.extend_from_slice(&code[24..]);
        replacement
    })
}

fn own_grid_interleaved_effect(class: &[u8]) -> Vec<u8> {
    own_grid_code_variant(class, |code, _| {
        assert_eq!(code[17], 0xb8, "BCI 17 is the existing Main.mark call");
        assert_eq!(code[23], 0x53, "first child element store is aastore");
        let mut replacement = code[..24].to_vec();
        replacement.extend([0x04, 0xb8, code[18], code[19], 0x57]);
        replacement.extend_from_slice(&code[24..]);
        replacement
    })
}

fn own_grid_object_child(class: &[u8]) -> Vec<u8> {
    own_grid_code_variant(class, |code, pool| {
        assert_eq!(code[7], 0xbd, "BCI 7 is the child anewarray");
        let object = pool
            .iter()
            .find(|entry| {
                matches!(
                    &entry.kind,
                    jarde_reader::classfile::CpEntryKind::Class { name, .. }
                        if name.0 == b"java/lang/Object"
                )
            })
            .expect("the companion observer gives this class an Object class entry")
            .index;
        code[8..10].copy_from_slice(&object.to_be_bytes());
        code.clone()
    })
}

fn assert_own_grid_structure(arrays: &ArrayInitializers, ssa: &SsaTable) {
    assert_eq!(
        arrays.allocations.len(),
        3,
        "parent and both child arrays commit"
    );
    assert_eq!(
        arrays.allocations.keys().copied().collect::<Vec<_>>(),
        vec![1, 7, 28],
        "the only committed arrays are the exact parent and children"
    );
    let parent = arrays.at_allocation(1).expect("outer Base[][] candidate");
    assert_eq!(parent.consumer, 46);
    assert_eq!(parent.children, vec![7, 28]);
    assert_eq!(parent.elements.len(), 2);
    for (allocation, store) in [(7, 24), (28, 45)] {
        let child = arrays
            .at_allocation(allocation)
            .expect("child array candidate");
        assert_eq!(child.consumer, store, "child has its exact parent aastore");
    }
    assert_eq!(
        arrays.pending_sites.len(),
        2,
        "both object constructors transfer once"
    );
    assert!(arrays.pending_sites.contains_key(&12));
    assert!(arrays.pending_sites.contains_key(&33));

    let mut ownership = BTreeSet::new();
    for node in arrays.allocations.values() {
        for bci in &node.owned {
            assert!(
                ownership.insert(*bci),
                "array ownership is disjoint at BCI {bci}"
            );
        }
    }
    for (head, site) in &arrays.pending_sites {
        assert_eq!(*head, site.head);
        for bci in &site.owned {
            assert!(
                ownership.insert(*bci),
                "site/array ownership is disjoint at BCI {bci}"
            );
        }
    }
    for (store, value) in [
        (24, arrays.at_allocation(7).unwrap().final_value),
        (45, arrays.at_allocation(28).unwrap().final_value),
    ] {
        let instruction = ssa.blocks()[0]
            .instructions()
            .iter()
            .find(|instruction| instruction.bci() == store)
            .expect("parent aastore instruction");
        assert_eq!(
            stack_operands(instruction).get(2).map(|(_, value)| *value),
            Some(value)
        );
    }
    assert_eq!(
        parent.elements,
        vec![
            (arrays.at_allocation(7).unwrap().final_value, 24),
            (arrays.at_allocation(28).unwrap().final_value, 45),
        ]
    );
    for (allocation, store, site_head) in [(7, 23, 12), (28, 44, 33)] {
        let child = arrays.at_allocation(allocation).expect("child array");
        assert_eq!(child.element_sites, vec![Some(site_head)]);
        let element_store = ssa.blocks()[0]
            .instructions()
            .iter()
            .find(|instruction| instruction.bci() == store)
            .expect("child element aastore");
        let stored_object = stack_operands(element_store)[2].1;
        assert_eq!(
            arrays.pending_sites[&site_head].finished_value,
            Some(stored_object)
        );
        assert_eq!(child.elements[0].0, stored_object);
    }
}

#[test]
fn direct_child_array_chain_is_structural_and_commits_only_as_a_whole() {
    const JAVAC8: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac8/classes/Main.class"
    );
    const JAVAC23: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac23/classes/Main.class"
    );

    for (release, original) in [(8, JAVAC8), (23, JAVAC23)] {
        let (analysis, _) = analyze_own_grid(original, release);
        let ssa = analysis.ir().ssa().expect("SSA");
        let mut budget = child_array_test_budget();
        let arrays = prove_own_grid(&analysis, &mut budget)
            .expect("complete parent/child and construction proof");
        assert_own_grid_structure(&arrays, ssa);

        // All three byte-valid structural controls are rejected before a candidate or pending
        // construction Site can be committed. The duplicate produces distinct SSA outputs;
        // the old child ValueId has one reader (the unsupported dup), not two reader records.
        for variant in [
            own_grid_index_reordered(original),
            own_grid_extra_reader(original),
            own_grid_interleaved_effect(original),
        ] {
            let (analysis, _) = analyze_own_grid(&variant, release);
            let mut budget = child_array_test_budget();
            let arrays = prove_own_grid(&analysis, &mut budget)
                .expect("negative structural controls are bounded refusals");
            assert!(
                arrays.allocations.is_empty(),
                "no partial array chain commits"
            );
            assert!(
                arrays.pending_sites.is_empty(),
                "no construction Site half-commits"
            );
        }

        // Object[] is a verifier-legal child value for an aastore into Base[][], but it is not
        // Java-assignable to Base[]. Structure remains closed here; Builder's exact store/type
        // presentation check is independently exercised by the integration test.
        let variant = own_grid_object_child(original);
        let (analysis, _) = analyze_own_grid(&variant, release);
        let ssa = analysis.ir().ssa().expect("Object child SSA");
        let mut budget = child_array_test_budget();
        let arrays = prove_own_grid(&analysis, &mut budget)
            .expect("Object[] child has a closed structural chain");
        assert_own_grid_structure(&arrays, ssa);
        assert!(matches!(
            Operations::of(analysis.ir().code().expect("Code"), analysis.ir().constant_pool())
                .get(7),
            Some(Operation::NewArray {
                element: Type::Reference(name),
                ..
            }) if name == "java.lang.Object"
        ));

        // Stop in the actual second child-array element scan: the effects census, later
        // instructions, allocation and length-use proof are funded, so its first `dup` at
        // BCI 31 is the next IrItems charge. This is distinct from the constructor's argument
        // verifier, whose first AnalysisSteps charge is BCI 37.
        let (analysis, _) = analyze_own_grid(original, release);
        let ssa = analysis.ir().ssa().expect("SSA");
        let block = ssa.blocks()[0].instructions();
        let before_child_dup = u64::try_from(ssa.effects().instructions().len())
            .expect("effect count fits u64")
            + u64::try_from(
                block
                    .iter()
                    .filter(|instruction| instruction.bci() > 28)
                    .count(),
            )
            .expect("later instruction count fits u64")
            + 3; // BCI 28 census + length single-use position + its one reader.
        let mut limits = child_array_test_budget().limits().clone();
        limits.ir_items = before_child_dup;
        let mut child_limited = Budget::new(limits);
        assert!(matches!(
            prove_own_grid(&analysis, &mut child_limited),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                at: Some(31),
                ..
            })
        ));

        // The separate constructor argument budget control proves its own boundary; it must
        // not be described as charging each child-array instruction.
        let mut limits = child_array_test_budget().limits().clone();
        limits.analysis_steps = 0;
        let mut limited = Budget::new(limits);
        assert!(matches!(
            prove_own_grid(&analysis, &mut limited),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                at: Some(37),
                ..
            })
        ));
        let mut cancelled = child_array_test_budget();
        cancelled.cancellation_token().cancel();
        let first_effect = ssa
            .effects()
            .instructions()
            .first()
            .expect("the array method has effects")
            .bci();
        assert!(matches!(
            prove_own_grid(&analysis, &mut cancelled),
            Err(crate::stop::StopReason::Cancelled { at: Some(at) })
                if at == first_effect
        ));
    }
}

#[test]
fn direct_child_array_builder_uses_exact_store_type_proofs_and_stops_atomically() {
    const JAVAC8: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac8/classes/Main.class"
    );
    const JAVAC23: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-heterogeneous-array-initializers-v3/direct/javac23/classes/Main.class"
    );
    let exact_widenings = [
        crate::report::ReferenceRelationInput {
            relation: crate::report::ReferenceRelation::SelectedHeaders,
            bci: 24,
            source: "DerivedA[]".to_owned(),
            target: "Base[]".to_owned(),
        },
        crate::report::ReferenceRelationInput {
            relation: crate::report::ReferenceRelation::SelectedHeaders,
            bci: 45,
            source: "DerivedB[]".to_owned(),
            target: "Base[]".to_owned(),
        },
    ];

    for (release, original) in [(8, JAVAC8), (23, JAVAC23)] {
        let (analysis, physical_method) = analyze_own_grid(original, release);
        let mut budget = child_array_test_budget();
        let program = build_own_grid(
            &analysis,
            &physical_method,
            &exact_widenings,
            &mut budget,
            false,
        )
        .expect("the exact child-store type facts build the complete body");
        assert!(
            !program.ragged,
            "both exact Derived[] to Base[] stores present"
        );
        assert_eq!(
            program.statements, 1,
            "the complete return is one statement"
        );
        let complete_ir_items = budget
            .usage()
            .counted_usage(CountedBudgetDimension::IrItems);

        let missing_or_mismatched_types = [
            ("missing snapshot widening", Vec::new()),
            (
                "wrong source type at the right store",
                vec![
                    crate::report::ReferenceRelationInput {
                        relation: crate::report::ReferenceRelation::SelectedHeaders,
                        bci: 24,
                        source: "DerivedB[]".to_owned(),
                        target: "Base[]".to_owned(),
                    },
                    exact_widenings[1].clone(),
                ],
            ),
            (
                "wrong target type at the right store",
                vec![
                    crate::report::ReferenceRelationInput {
                        relation: crate::report::ReferenceRelation::SelectedHeaders,
                        bci: 24,
                        source: "DerivedA[]".to_owned(),
                        target: "LocalInterface[]".to_owned(),
                    },
                    exact_widenings[1].clone(),
                ],
            ),
        ];
        for (case, widenings) in missing_or_mismatched_types {
            let mut budget = child_array_test_budget();
            let program =
                build_own_grid(&analysis, &physical_method, &widenings, &mut budget, false)
                    .expect("missing or mismatched type facts are presentation refusals");
            assert!(program.ragged, "{case} cannot justify store BCI 24");
        }

        let mut wrong_store = exact_widenings.clone();
        wrong_store[0].bci = 23;
        let mut budget = child_array_test_budget();
        let program = build_own_grid(
            &analysis,
            &physical_method,
            &wrong_store,
            &mut budget,
            false,
        )
        .expect("a mismatched store proof is a presentation refusal");
        assert!(
            program.ragged,
            "a proof at BCI 23 cannot justify store BCI 24"
        );

        let mut limits = child_array_test_budget().limits().clone();
        limits.ir_items = complete_ir_items - 1;
        let mut limited = Budget::new(limits);
        assert!(matches!(
            build_own_grid(
                &analysis,
                &physical_method,
                &exact_widenings,
                &mut limited,
                false,
            ),
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                at: Some(46),
                ..
            })
        ));

        let mut cancelled = child_array_test_budget();
        assert!(matches!(
            build_own_grid(
                &analysis,
                &physical_method,
                &exact_widenings,
                &mut cancelled,
                true,
            ),
            Err(crate::stop::StopReason::Cancelled { at: None })
        ));
    }
}

#[test]
fn local_declaration_source_name_requires_one_complete_nongeneric_member_path() {
    let member_definition = test_definition("pkg/Outer$Member");
    let target = test_member_target(member_definition.clone(), 0);
    let ty = Type::Reference("pkg.Outer$Member".to_owned());
    assert_eq!(
        local_declaration_source_type_name(&ty, std::slice::from_ref(&target)),
        Some("pkg.Outer.Member".to_owned())
    );

    // A legal top-level name containing `$` has no InnerClasses source-path proof, so it is
    // emitted exactly as the semantic type already spells it.
    assert_eq!(
        local_declaration_source_type_name(
            &Type::Reference("pkg.Outer$TopLevel".to_owned()),
            std::slice::from_ref(&target),
        ),
        None
    );
    let mut missing_path = target.clone();
    missing_path.source_type_path.clear();
    assert_eq!(
        local_declaration_source_type_name(&ty, &[missing_path]),
        None
    );

    // Same binary name from two physical definitions is not a source-name choice.
    let duplicate = test_member_target(test_definition("other-definition"), 0);
    assert_eq!(
        local_declaration_source_type_name(&ty, &[target.clone(), duplicate]),
        None
    );

    // A generic source path cannot be projected onto the raw semantic reference.
    let generic = test_member_target(member_definition, 1);
    assert_eq!(
        local_declaration_source_type_name(&ty, std::slice::from_ref(&generic)),
        None
    );

    // A conflicting final source segment is rejected even if the binary spelling matches.
    let mut conflicting = target;
    conflicting.source_type_path[1].source_name = "pkg.Outer.Other".to_owned();
    assert_eq!(
        local_declaration_source_type_name(&ty, &[conflicting]),
        None
    );
}

#[test]
fn outer_super_raw_target_spelling_checks_the_complete_descriptor() {
    use crate::source_proof::source_method_target_is_spellable;
    let owner = JvmBytes::from_unicode("p/𐐀Base");
    let name = JvmBytes::from_unicode("𐐀combine");
    assert!(source_method_target_is_spellable(
        &JvmBytes::from_unicode("p/_"),
        &name,
        &JvmBytes::from_unicode("(II)I"),
    ));
    for descriptor in ["(Lp/𐐀Token;)Lp/𐐀Token;", "([Lp/𐐀Token;)V", "(Lp/_;)Lp/_;"] {
        assert!(source_method_target_is_spellable(
            &owner,
            &name,
            &JvmBytes::from_unicode(descriptor),
        ));
    }
    for descriptor in ["(Lp/a-b;)I", "(I)Lp/a-b;", "(I)Vextra", "(V)I"] {
        assert!(!source_method_target_is_spellable(
            &owner,
            &name,
            &JvmBytes::from_unicode(descriptor),
        ));
    }
    assert!(!source_method_target_is_spellable(
        &owner,
        &name,
        &JvmBytes(b"(L\xed\xa0;)I".to_vec()),
    ));
}

#[test]
fn outer_super_handoff_projects_exact_bridge_and_refuses_a_stale_argument() {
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

    const MEMBER: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects$Member.class"
    );
    const OUTER: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/outer-super-bridge-effects/OuterSuperEffects.class"
    );
    let mut budget = Budget::new(jarde_reader::budget::Limits {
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
    });
    let member_snapshot =
        ArtifactSnapshot::open(ArtifactInput::bytes(MEMBER.to_vec()), &mut budget)
            .expect("member fixture opens");
    let outer_snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(OUTER.to_vec()), &mut budget)
        .expect("outer fixture opens");
    let definition = |snapshot: &ArtifactSnapshot, bytes: &[u8]| PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(bytes).to_hex().to_string()),
            length: u64::try_from(bytes.len()).expect("fixture length fits"),
        },
        variant: PhysicalVariant::Base,
    };
    let member_definition = definition(&member_snapshot, MEMBER);
    let outer_definition = definition(&outer_snapshot, OUTER);
    let domain = LoadDomain {
        loader: LoaderId("app".to_string()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![
            LoadRoot::StandaloneClass {
                snapshot: member_snapshot.id().clone(),
            },
            LoadRoot::StandaloneClass {
                snapshot: outer_snapshot.id().clone(),
            },
        ],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let environment = ResolutionEnvironment {
        runtime: RuntimeView {
            physical: PhysicalView {
                snapshot: member_snapshot.id().clone(),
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
    };
    let caller = PhysicalMethodId {
        owner: member_definition.clone(),
        name: JvmBytes(b"run".to_vec()),
        descriptor: JvmBytes(b"(Z)I".to_vec()),
    };
    let analysis = analyze_method_ir(
        &[member_snapshot, outer_snapshot],
        &MethodAnalysisRequest {
            environment,
            method: caller.clone(),
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("member run analyzes");
    let facts = crate::facts::RecoveryFacts::new(
        crate::facts::MethodFacts::new("run", "(Z)I", 2)
            .with_access_flags(0)
            .with_declaring_class(crate::facts::DeclaringClass::new(
                "OuterSuperEffects$Member",
                0,
            )),
    );
    let reads = [crate::report::CapturedOuterReadInput {
        method: caller.clone(),
        read_bci: 1,
        field_owner: jarde_reader::model::JvmBytes::from_unicode("OuterSuperEffects$Member"),
        field_name: jarde_reader::model::JvmBytes::from_unicode("this$0"),
        field_descriptor: jarde_reader::model::JvmBytes::from_unicode("LOuterSuperEffects;"),
        outer_internal_name: jarde_reader::model::JvmBytes::from_unicode("OuterSuperEffects"),
        outer_source_name: "OuterSuperEffects".to_string(),
        constructor: PhysicalMethodId {
            owner: member_definition,
            name: JvmBytes(b"<init>".to_vec()),
            descriptor: JvmBytes(b"(LOuterSuperEffects;)V".to_vec()),
        },
        constructor_write_bci: 2,
    }];
    let valid = crate::report::OuterSuperCallInput {
        caller,
        call_bci: 14,
        capture_read_bci: 1,
        argument_bcis: vec![6, 11],
        bridge: PhysicalMethodId {
            owner: outer_definition,
            name: JvmBytes(b"access$001".to_vec()),
            descriptor: JvmBytes(b"(LOuterSuperEffects;II)I".to_vec()),
        },
        bridge_invoke_bci: 3,
        outer_source_name: "OuterSuperEffects".to_string(),
        target_owner: JvmBytes::from_unicode("EffectsBase"),
        target_name: JvmBytes::from_unicode("combine"),
        target_descriptor: JvmBytes::from_unicode("(II)I"),
    };
    let valid_calls = [valid.clone()];
    let request = crate::report::RecoveryRequest::new(
        analysis.ir(),
        &facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    )
    .with_captured_outer_reads(&reads)
    .with_outer_super_calls(&valid_calls)
    .with_evidence(crate::evidence::RecoveryEvidenceRequest::all());
    let report = crate::report::recover(&request, &mut budget);
    assert!(report.produced(), "{:?}", report.stop());
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Structured);
    assert!(
        report.text.contains("OuterSuperEffects.super.combine("),
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("tick(").count(), 2, "{}", report.text);
    assert!(
        report
            .text
            .find("tick(1,")
            .expect("first argument is tick(1, ...)")
            < report
                .text
                .find("tick(2,")
                .expect("second argument is tick(2, ...)"),
        "{}",
        report.text
    );
    let bridge_origin = report.source_map.segments().iter().find(|segment| {
        segment.origin().primary().bci() == 14
            && segment.origin().primary().method() == Some(&valid.caller)
            && segment
                .origin()
                .derived()
                .iter()
                .any(|origin| origin.bci() == 1 && origin.method() == Some(&valid.caller))
            && segment
                .origin()
                .derived()
                .iter()
                .any(|origin| origin.bci() == 3 && origin.method() == Some(&valid.bridge))
    });
    assert!(bridge_origin.is_some(), "bridge origin was not carried");

    let request = crate::report::RecoveryRequest::new(
        analysis.ir(),
        &facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    )
    .with_captured_outer_reads(&reads);
    let ordinary = crate::report::recover(&request, &mut budget);
    assert!(ordinary.produced(), "{:?}", ordinary.stop());
    assert!(ordinary.text.contains("access$001("), "{}", ordinary.text);
    assert!(
        !ordinary.text.contains(".super.combine("),
        "{}",
        ordinary.text
    );

    let mut stale_argument = valid.clone();
    stale_argument.argument_bcis[1] = 10;
    let mut unspellable_owner = valid.clone();
    unspellable_owner.target_owner = JvmBytes::from_unicode("p/a-b");
    let mut unspellable_name = valid.clone();
    unspellable_name.target_name = JvmBytes::from_unicode("a-b");
    let mut malformed_name = valid.clone();
    malformed_name.target_name = JvmBytes(vec![0xed, 0xa0]);
    let mut stale_bridge = valid;
    stale_bridge.bridge.name.0 = b"access$002".to_vec();
    for invalid in [
        stale_argument,
        stale_bridge,
        unspellable_owner,
        unspellable_name,
        malformed_name,
    ] {
        let invalid_calls = [invalid];
        let request = crate::report::RecoveryRequest::new(
            analysis.ir(),
            &facts,
            crate::pass::JAVA_8,
            jarde_reader::view::RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: jarde_reader::view::LayoutMode::Generic,
            },
        )
        .with_captured_outer_reads(&reads)
        .with_outer_super_calls(&invalid_calls);
        let report = crate::report::recover(&request, &mut budget);
        assert!(matches!(
            report.stop(),
            Some(StopReason::EvidenceRefused {
                code: "jre_outer_super_call_refused",
                at: Some(14),
                ..
            })
        ));
    }
}

#[test]
fn a_proved_member_construction_keeps_the_qualifier_and_hides_only_the_physical_prefix() {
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

    const CALLER: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/inner-generic-instance-constructor/simple-member/classes/nested/UseInner.class"
    );
    let mut budget = Budget::new(jarde_reader::budget::Limits {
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
    });
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(CALLER.to_vec()), &mut budget)
        .expect("the frozen caller class opens");
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(CALLER).to_hex().to_string()),
            length: u64::try_from(CALLER.len()).expect("fixture length fits u64"),
        },
        variant: PhysicalVariant::Base,
    };
    let domain = LoadDomain {
        loader: LoaderId("app".to_string()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let environment = ResolutionEnvironment {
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
    };
    let descriptor = "(Lnested/SimpleOuter;I)Ljava/lang/Object;";
    let analysis = analyze_method_ir(
        &[snapshot],
        &MethodAnalysisRequest {
            environment,
            method: PhysicalMethodId {
                owner: definition.clone(),
                name: JvmBytes(b"make".to_vec()),
                descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
            },
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the frozen method completes JVM IR analysis");
    let method = crate::facts::MethodFacts::new("make", descriptor, 2)
        .with_access_flags(0x0009)
        .with_declaring_class(crate::facts::DeclaringClass::new("nested/UseInner", 0x0031));
    let facts = crate::facts::RecoveryFacts::new(method);
    let targets = [crate::report::MemberInnerTargetInput {
        // This direct layer test exercises the already-proved handoff shape. The class-source
        // adapter separately proves and supplies the target's actual physical definition.
        definition,
        owner: jarde_reader::model::JvmBytes::from_unicode("nested/SimpleOuter$Inner"),
        outer: jarde_reader::model::JvmBytes::from_unicode("nested/SimpleOuter"),
        simple_name: "Inner".to_string(),
        constructor_descriptor: jarde_reader::model::JvmBytes::from_unicode(
            "(Lnested/SimpleOuter;I)V",
        ),
        capture_field: jarde_reader::model::JvmBytes::from_unicode("this$0"),
        generic_diamond: false,
        source_type_path: Vec::new(),
    }];
    let request = crate::report::RecoveryRequest::new(
        analysis.ir(),
        &facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    )
    .with_member_inner_targets(&targets)
    .with_evidence(crate::evidence::RecoveryEvidenceRequest::all());
    let report = crate::report::recover(&request, &mut budget);

    assert!(report.produced(), "{:?}", report.stop());
    assert_eq!(report.representation, jarde_jvm::ir::Representation::Java);
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Structured);
    assert!(
        report
            .text
            .contains("return arg0.new Inner(nested.SimpleOuter.mark(\"A\", arg1));"),
        "{}",
        report.text
    );
    let [site] = report.news.as_slice() else {
        panic!(
            "the presented body records its one construction site: {:?}",
            report.news
        );
    };
    assert!(site.presented(), "{site:?}");
    assert_eq!(
        site.arguments,
        [5, 13],
        "the record keeps physical arguments"
    );
    for bci in [4, 5, 6, 9, 13, 16] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no source-map span"
        );
    }
}

/// One assembled `Test.method` body, run through the same analysis and recovery a real class
/// gets, so the floating-constant shapes are judged against a real run's tables and not
/// against a hand-built fixture of this test's own choosing.
fn recovered_synthetic(
    class_bytes: &[u8],
    descriptor: &[u8],
    parameters: u16,
) -> crate::report::RecoveryReport {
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

    let mut budget = Budget::new(jarde_reader::budget::Limits {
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
    });
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class_bytes.to_vec()), &mut budget)
        .expect("the assembled class opens");
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(class_bytes).to_hex().to_string()),
            length: u64::try_from(class_bytes.len()).expect("fixture length fits u64"),
        },
        variant: PhysicalVariant::Base,
    };
    let domain = LoadDomain {
        loader: LoaderId("app".to_string()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let environment = ResolutionEnvironment {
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
    };
    let analysis = analyze_method_ir(
        &[snapshot],
        &MethodAnalysisRequest {
            environment,
            method: PhysicalMethodId {
                owner: definition,
                name: JvmBytes(b"method".to_vec()),
                descriptor: JvmBytes(descriptor.to_vec()),
            },
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the assembled method completes JVM IR analysis");
    let method = crate::facts::MethodFacts::new(
        "method",
        String::from_utf8_lossy(descriptor).into_owned(),
        parameters,
    )
    .with_access_flags(0x0009)
    .with_declaring_class(crate::facts::DeclaringClass::new("Test", 0x0021));
    let facts = crate::facts::RecoveryFacts::new(method);
    let request = crate::report::RecoveryRequest::new(
        analysis.ir(),
        &facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    )
    .with_evidence(crate::evidence::RecoveryEvidenceRequest::all());
    crate::report::recover(&request, &mut budget)
}

/// A real `fneg` of the canonical NaN must not become `-(0.0f / 0.0f)`: javac folds that back
/// to the *positive* NaN, while the JVM's `fneg` flipped the sign. The operand therefore goes
/// through the accepted named-value save, and the negation stays a runtime operation on a
/// non-final local.
#[test]
fn a_closed_nan_negation_saves_its_operand_so_the_real_operation_stays_runtime() {
    // ldc 20 (float 0x7fc00000); fneg; freturn
    let class_bytes = jarde_reader::classfile::test_class::single_method_floating(
        52,
        1,
        0,
        4,
        &0x7fc0_0000u32.to_be_bytes(),
        b"()F",
        &[0x12, 20, 0x76, 0xae],
    );
    let report = recovered_synthetic(&class_bytes, b"()F", 0);
    assert!(
        report.produced(),
        "stop={:?} text={}",
        report.stop(),
        report.text
    );
    assert_eq!(report.representation, jarde_jvm::ir::Representation::Java);
    assert!(
        report
            .text
            .contains("float saved0 = 0x0.000000p-126f / 0x0.000000p-126f;"),
        "the admitted NaN is the saved operand:\n{}",
        report.text
    );
    assert!(
        report.text.contains("return -saved0;"),
        "the negation reads the non-final local, so no compiler fold can touch it:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("return -0x"),
        "the negation must not be spelled over the constant tree:\n{}",
        report.text
    );

    // The same shape on a double: ldc2_w 20 (double 0x7ff8000000000000); dneg; dreturn.
    let class_bytes = jarde_reader::classfile::test_class::single_method_floating(
        52,
        1,
        0,
        6,
        &0x7ff8_0000_0000_0000u64.to_be_bytes(),
        b"()D",
        &[0x14, 0, 20, 0x77, 0xaf],
    );
    let report = recovered_synthetic(&class_bytes, b"()D", 0);
    assert!(
        report.produced(),
        "stop={:?} text={}",
        report.stop(),
        report.text
    );
    assert!(
        report
            .text
            .contains("double saved0 = 0x0.0000000000000p-1022d / 0x0.0000000000000p-1022d;"),
        "the admitted double NaN is the saved operand:\n{}",
        report.text
    );
    assert!(
        report.text.contains("return -saved0;"),
        "the double negation stays a runtime operation:\n{}",
        report.text
    );
}

/// The same closed shape over finite values gains no local: a finite literal round-trips its
/// hex spelling exactly and the fold computes the bits the JVM computed, and a tree a
/// parameter participates in is not a compile-time constant at all.
#[test]
fn finite_and_open_negations_render_inline_without_a_saved_local() {
    // fconst_1; fneg; freturn
    let finite = jarde_reader::classfile::test_class::single_method_floating(
        52,
        1,
        0,
        4,
        &0u32.to_be_bytes(),
        b"()F",
        &[0x0c, 0x76, 0xae],
    );
    let report = recovered_synthetic(&finite, b"()F", 0);
    assert!(
        report.produced(),
        "stop={:?} text={}",
        report.stop(),
        report.text
    );
    assert!(
        report.text.contains("return -0x1.000000p0f;"),
        "a finite negation is its own text:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("saved"),
        "finite constants never gain a saved local:\n{}",
        report.text
    );

    // fload_0; fconst_0; fadd; fneg; freturn — the parameter keeps the tree open.
    let open = jarde_reader::classfile::test_class::single_method_floating(
        52,
        2,
        1,
        4,
        &0u32.to_be_bytes(),
        b"(F)F",
        &[0x22, 0x0b, 0x62, 0x76, 0xae],
    );
    let report = recovered_synthetic(&open, b"(F)F", 1);
    assert!(
        report.produced(),
        "stop={:?} text={}",
        report.stop(),
        report.text
    );
    assert!(
        report.text.contains("return -(arg0 + 0x0.000000p-126f);"),
        "the open tree renders inline:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("saved"),
        "a non-constant tree never gains a saved local:\n{}",
        report.text
    );
}

/// A NaN bit pattern this change cannot present — here one payload bit — names no expression.
/// The body stays a quote, the constant's own BCI is in it, and nothing is normalized to the
/// default NaN.
#[test]
fn an_unpresentable_nan_bit_pattern_is_refused_at_its_own_bci() {
    // ldc 20 (float 0x7fc00001, one payload bit); freturn
    let class_bytes = jarde_reader::classfile::test_class::single_method_floating(
        52,
        1,
        0,
        4,
        &0x7fc0_0001u32.to_be_bytes(),
        b"()F",
        &[0x12, 20, 0xae],
    );
    let report = recovered_synthetic(&class_bytes, b"()F", 0);
    // The quote names the failed consumer (BCI 2, the `freturn` whose statement the quote
    // replaces) and the constant beside it (BCI 0).
    assert!(
        report.text.contains("@bytecode 2 0"),
        "the constant's own BCI stays visible beside its consumer:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("0x0.000000p-126f"),
        "nothing is normalized into a presentable pattern:\n{}",
        report.text
    );
    assert_ne!(
        report.representation,
        jarde_jvm::ir::Representation::Java,
        "the refusal is a stated boundary, not a recovery:\n{}",
        report.text
    );
}

#[test]
fn member_constructor_boolean_adaptation_uses_the_tail_descriptor_position() {
    let source_arguments = typed_arguments_with_offset(
        b"(Lnested/SimpleOuter;ZI)V",
        vec![
            Expr::direct(ExprKind::Integer(1), 12),
            Expr::direct(ExprKind::Integer(7), 13),
        ],
        1,
    );
    assert!(matches!(source_arguments[0].kind, ExprKind::Boolean(true)));
    assert!(matches!(source_arguments[1].kind, ExprKind::Integer(7)));

    let wrong_arity = typed_arguments_with_offset(
        b"(Lnested/SimpleOuter;ZI)V",
        vec![Expr::direct(ExprKind::Integer(1), 12)],
        1,
    );
    assert!(matches!(wrong_arity[0].kind, ExprKind::Integer(1)));
}

#[test]
fn quoted_call_loads_are_added_in_source_order_without_duplicates() {
    let mut quote = vec![4, 1];
    append_quoted_stable_loads(&mut quote, BTreeSet::from([0, 3, 4]), None)
        .expect("an unbudgeted quote extension cannot stop");
    assert_eq!(quote, [4, 1, 0, 3]);
}

#[test]
fn array_reference_widening_uses_only_bounded_component_evidence() {
    for (presented, required) in [
        ("int[][]", "java.lang.Object[]"),
        ("java.lang.String[]", "java.lang.Object[]"),
        ("java.lang.String[][]", "java.lang.Object[][]"),
        ("java.lang.String[][]", "java.lang.Object[]"),
        ("int[]", "java.lang.Cloneable"),
        ("java.lang.String[]", "java.io.Serializable"),
        ("int[][]", "java.lang.Cloneable[]"),
        ("java.lang.String[][]", "java.io.Serializable[]"),
        ("int[][]", "int[][]"),
    ] {
        assert!(
            array_reference_widens(presented, required),
            "{presented} should widen to {required}"
        );
    }

    for (presented, required) in [
        ("int[]", "java.lang.Object[]"),
        ("int[][]", "java.lang.Object[][]"),
        ("java.lang.String[]", "java.lang.Object[][]"),
        ("int[]", "java.lang.Cloneable[]"),
        ("java.lang.String[]", "java.lang.Cloneable[]"),
        ("example.Child[]", "example.UserMarker"),
        ("example.Child[]", "example.Parent[]"),
        ("example.Implementation[]", "example.Interface[]"),
        ("example.Child", "example.Parent[]"),
        ("example.Child[]", "example.Parent"),
        ("void[]", "java.lang.Object[]"),
    ] {
        assert!(
            !array_reference_widens(presented, required),
            "{presented} must not widen to {required} from array shape alone"
        );
    }

    // JVMS descriptors cap array rank at 255. The walk accepts a valid boundary rank and
    // rejects an over-bound spelling before comparing any components.
    let rank_255 = format!("int{}", "[]".repeat(255));
    let rank_256 = format!("int{}", "[]".repeat(256));
    assert!(array_reference_widens(&rank_255, "java.lang.Object[]"));
    assert!(!array_reference_widens(&rank_256, "java.lang.Object[]"));
    assert!(!array_reference_widens(&rank_255, &rank_256));
}

#[test]
fn platform_reference_argument_widening_reaches_exactly_the_java_util_table_ancestors() {
    // One positive per direct row of the release-8 `java.util` collection tree, including the
    // multi-level walks (a `TreeSet` value reaches `Set` through `NavigableSet` and `SortedSet`,
    // an `ArrayDeque` value reaches `Iterable` through `Deque`/`Queue`/`Collection`, and a
    // `Properties` value reaches `Map` through `Hashtable`) and every intermediate ancestor a
    // descriptor can name. `List -> Iterable` also stays the walk's own answer.
    for (presented, required) in [
        ("java.util.List", "java.lang.Iterable"),
        ("java.util.List", "java.util.Collection"),
        ("java.util.Set", "java.util.Collection"),
        ("java.util.Queue", "java.util.Collection"),
        ("java.util.Queue", "java.lang.Iterable"),
        ("java.util.Deque", "java.util.Queue"),
        ("java.util.Deque", "java.util.Collection"),
        ("java.util.SortedSet", "java.util.Set"),
        ("java.util.SortedSet", "java.util.Collection"),
        ("java.util.NavigableSet", "java.util.SortedSet"),
        ("java.util.NavigableSet", "java.util.Set"),
        ("java.util.SortedMap", "java.util.Map"),
        ("java.util.NavigableMap", "java.util.SortedMap"),
        ("java.util.NavigableMap", "java.util.Map"),
        ("java.util.AbstractCollection", "java.lang.Iterable"),
        ("java.util.AbstractList", "java.util.List"),
        ("java.util.AbstractSequentialList", "java.util.List"),
        ("java.util.AbstractSet", "java.util.Set"),
        ("java.util.AbstractMap", "java.util.Map"),
        ("java.util.ArrayList", "java.util.List"),
        ("java.util.ArrayList", "java.util.Collection"),
        ("java.util.ArrayList", "java.lang.Iterable"),
        ("java.util.LinkedList", "java.util.List"),
        ("java.util.LinkedList", "java.util.Deque"),
        ("java.util.LinkedList", "java.util.Queue"),
        ("java.util.Vector", "java.util.List"),
        ("java.util.Vector", "java.util.Collection"),
        ("java.util.Stack", "java.util.List"),
        ("java.util.Stack", "java.util.Vector"),
        ("java.util.HashSet", "java.util.Set"),
        ("java.util.HashSet", "java.util.Collection"),
        ("java.util.LinkedHashSet", "java.util.Set"),
        ("java.util.LinkedHashSet", "java.util.HashSet"),
        ("java.util.TreeSet", "java.util.NavigableSet"),
        ("java.util.TreeSet", "java.util.SortedSet"),
        ("java.util.TreeSet", "java.util.Set"),
        ("java.util.HashMap", "java.util.Map"),
        ("java.util.LinkedHashMap", "java.util.Map"),
        ("java.util.LinkedHashMap", "java.util.HashMap"),
        ("java.util.Hashtable", "java.util.Map"),
        ("java.util.Properties", "java.util.Map"),
        ("java.util.Properties", "java.util.Hashtable"),
        ("java.util.TreeMap", "java.util.NavigableMap"),
        ("java.util.TreeMap", "java.util.SortedMap"),
        ("java.util.TreeMap", "java.util.Map"),
        ("java.util.ArrayDeque", "java.util.Deque"),
        ("java.util.ArrayDeque", "java.util.Queue"),
        ("java.util.ArrayDeque", "java.util.Collection"),
        // The two `java.io` rows of the three-layer stream chain, each one direct `extends`
        // of the release-8 class its own header names.
        ("java.io.FileInputStream", "java.io.InputStream"),
        ("java.io.InputStreamReader", "java.io.Reader"),
    ] {
        assert!(
            release_reference_argument_widens(8, presented, required),
            "{presented} must widen to {required} from the java.util table"
        );
    }

    // The refusals the closed set exists for: every release other than 8, the subpackages and
    // the non-collection `java.util` types (the `Dictionary` parent of `Hashtable`, the
    // `EnumSet`/`IdentityHashMap`/`PriorityQueue` implementations, the factories and `Date`),
    // the user classes, the downward and sibling directions, and the primitive/array shapes.
    for (release, presented, required) in [
        (7, "java.util.ArrayList", "java.util.List"),
        (9, "java.util.ArrayList", "java.util.List"),
        (7, "java.util.List", "java.lang.Iterable"),
        (9, "java.util.List", "java.lang.Iterable"),
        (8, "java.util.List", "java.lang.Object"),
        (8, "java.lang.Iterable", "java.util.List"),
        (8, "java.util.Collection", "java.util.List"),
        (8, "java.util.Map", "java.util.HashMap"),
        (8, "java.util.Set", "java.util.AbstractList"),
        (8, "example.List", "java.lang.Iterable"),
        (8, "java.util.List<String>", "java.lang.Iterable"),
        (8, "java.util.Dictionary", "java.util.Map"),
        (8, "java.util.Hashtable", "java.util.Dictionary"),
        (8, "java.util.EnumSet", "java.util.Set"),
        (8, "java.util.IdentityHashMap", "java.util.Map"),
        (8, "java.util.PriorityQueue", "java.util.Queue"),
        (8, "java.util.Collections", "java.util.List"),
        (8, "java.util.Date", "java.lang.Comparable"),
        (8, "java.util.concurrent.ConcurrentHashMap", "java.util.Map"),
        (8, "example.ArrayList", "java.util.List"),
        (8, "java.util.ArrayList", "java.util.Set"),
        (8, "java.util.ArrayList[]", "java.util.List[]"),
        (8, "int", "java.util.List"),
        (8, "java.util.ArrayList", "int"),
        // The `java.io` table is two rows and no hierarchy: the rows' own directions, the
        // neighbouring readers whose edges are not transcribed, and the interface positions
        // they never state all stay refused.
        (8, "java.io.InputStream", "java.io.FileInputStream"),
        (8, "java.io.InputStream", "java.io.Reader"),
        (8, "java.io.Reader", "java.io.InputStreamReader"),
        (8, "java.io.Reader", "java.io.InputStream"),
        (8, "java.io.FileInputStream", "java.io.Reader"),
        (8, "java.io.FileReader", "java.io.Reader"),
        (8, "java.io.BufferedReader", "java.io.Reader"),
        (8, "java.*", "java.io.InputStream"),
        (7, "java.io.FileInputStream", "java.io.InputStream"),
        (9, "java.io.FileInputStream", "java.io.InputStream"),
        (7, "java.io.InputStreamReader", "java.io.Reader"),
        (9, "java.io.InputStreamReader", "java.io.Reader"),
    ] {
        assert!(
            !release_reference_argument_widens(release, presented, required),
            "release {release}: {presented} must not widen to {required} from this table"
        );
    }
}

#[test]
fn java_lang_throwable_widening_reaches_exactly_the_table_ancestors() {
    // One positive per documented branch of the release-8 java.lang tree, including the
    // multi-level walks (an ArrayIndexOutOfBoundsException value reaches Throwable through
    // IndexOutOfBoundsException and RuntimeException) and every intermediate ancestor a
    // descriptor can name.
    for (presented, required) in [
        (
            "java.lang.IllegalStateException",
            "java.lang.RuntimeException",
        ),
        ("java.lang.IllegalStateException", "java.lang.Exception"),
        ("java.lang.IllegalStateException", "java.lang.Throwable"),
        (
            "java.lang.IllegalArgumentException",
            "java.lang.RuntimeException",
        ),
        ("java.lang.NullPointerException", "java.lang.Exception"),
        ("java.lang.ClassCastException", "java.lang.RuntimeException"),
        ("java.lang.ClassCastException", "java.lang.Throwable"),
        (
            "java.lang.ArrayIndexOutOfBoundsException",
            "java.lang.IndexOutOfBoundsException",
        ),
        (
            "java.lang.ArrayIndexOutOfBoundsException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.StringIndexOutOfBoundsException",
            "java.lang.Throwable",
        ),
        (
            "java.lang.NumberFormatException",
            "java.lang.IllegalArgumentException",
        ),
        (
            "java.lang.UnsupportedOperationException",
            "java.lang.Throwable",
        ),
        ("java.lang.SecurityException", "java.lang.Throwable"),
        (
            "java.lang.TypeNotPresentException",
            "java.lang.RuntimeException",
        ),
        ("java.lang.RuntimeException", "java.lang.Exception"),
        ("java.lang.Exception", "java.lang.Throwable"),
        ("java.lang.ClassNotFoundException", "java.lang.Exception"),
        ("java.lang.InterruptedException", "java.lang.Throwable"),
        (
            "java.lang.CloneNotSupportedException",
            "java.lang.Exception",
        ),
        ("java.lang.Error", "java.lang.Throwable"),
        ("java.lang.AssertionError", "java.lang.Error"),
        (
            "java.lang.OutOfMemoryError",
            "java.lang.VirtualMachineError",
        ),
        ("java.lang.OutOfMemoryError", "java.lang.Error"),
        ("java.lang.StackOverflowError", "java.lang.Throwable"),
        (
            "java.lang.ExceptionInInitializerError",
            "java.lang.LinkageError",
        ),
        (
            "java.lang.NoSuchMethodError",
            "java.lang.IncompatibleClassChangeError",
        ),
    ] {
        assert!(
            java_lang_throwable_widens(presented, required),
            "{presented} must widen to {required} from the java.lang table"
        );
    }

    // The refusals the closed set exists for: the same family's subpackages and user
    // classes, the non-ancestor java.lang names a slot can spell, the downward and sibling
    // directions, the primitive and array shapes, and the platform pair this answer must
    // not take over from `release_reference_argument_widens`.
    for (presented, required) in [
        ("java.io.IOException", "java.lang.Throwable"),
        ("java.io.IOException", "java.lang.Exception"),
        (
            "java.util.ConcurrentModificationException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.annotation.AnnotationTypeMismatchException",
            "java.lang.RuntimeException",
        ),
        ("example.MyException", "java.lang.Throwable"),
        ("java.lang.String", "java.lang.Throwable"),
        ("java.lang.StringBuilder", "java.lang.Throwable"),
        ("java.lang.IllegalStateException", "java.lang.Error"),
        ("java.lang.Exception", "java.lang.RuntimeException"),
        ("java.lang.Throwable", "java.lang.Exception"),
        ("java.lang.Throwable", "java.lang.Throwable"),
        ("java.util.List", "java.lang.Iterable"),
        ("int", "java.lang.Throwable"),
        ("boolean", "java.lang.Exception"),
        ("java.lang.IllegalStateException", "int"),
        ("java.lang.IllegalStateException[]", "java.lang.Throwable[]"),
        ("java.lang.RuntimeException<String>", "java.lang.Exception"),
    ] {
        assert!(
            !java_lang_throwable_widens(presented, required),
            "{presented} must not widen to {required} from the java.lang table"
        );
    }
}

#[test]
fn platform_interface_argument_widening_reaches_exactly_the_table_rows() {
    // One positive per row of the four tables, release 8 the only release they state.
    for (presented, required) in [
        ("java.lang.String", "java.lang.CharSequence"),
        ("java.lang.StringBuffer", "java.lang.CharSequence"),
        ("java.lang.StringBuilder", "java.lang.CharSequence"),
        ("java.nio.CharBuffer", "java.lang.CharSequence"),
        ("java.lang.String", "java.lang.Comparable"),
        ("java.lang.Byte", "java.lang.Comparable"),
        ("java.lang.Short", "java.lang.Comparable"),
        ("java.lang.Integer", "java.lang.Comparable"),
        ("java.lang.Long", "java.lang.Comparable"),
        ("java.lang.Float", "java.lang.Comparable"),
        ("java.lang.Double", "java.lang.Comparable"),
        ("java.lang.Character", "java.lang.Comparable"),
        ("java.lang.Boolean", "java.lang.Comparable"),
        ("java.lang.String", "java.io.Serializable"),
        ("java.lang.Byte", "java.io.Serializable"),
        ("java.lang.Short", "java.io.Serializable"),
        ("java.lang.Integer", "java.io.Serializable"),
        ("java.lang.Long", "java.io.Serializable"),
        ("java.lang.Float", "java.io.Serializable"),
        ("java.lang.Double", "java.io.Serializable"),
        ("java.lang.Character", "java.io.Serializable"),
        ("java.lang.Boolean", "java.io.Serializable"),
        ("java.util.EnumSet", "java.util.AbstractSet"),
        ("java.util.EnumSet", "java.util.Set"),
        ("java.util.EnumSet", "java.util.Collection"),
        ("java.util.EnumSet", "java.lang.Iterable"),
    ] {
        assert!(
            platform_interface_argument_widens(8, presented, required),
            "{presented} must widen to {required} from the interface tables"
        );
    }

    // The refusals the closed sets exist for: every release other than 8, the types outside
    // each table (the spec's own negative anchors, the `java.math`/`java.util` JDK implementers
    // no row names, the `javax.swing.text.Segment` the CharSequence javadoc lists but this
    // change's four rows do not), the downward and sibling directions, and the primitive,
    // array and generic shapes no row spells.
    for (release, presented, required) in [
        (7, "java.lang.String", "java.lang.CharSequence"),
        (9, "java.lang.String", "java.lang.CharSequence"),
        (7, "java.lang.Integer", "java.lang.Comparable"),
        (9, "java.lang.String", "java.io.Serializable"),
        (8, "java.lang.Integer", "java.lang.CharSequence"),
        (8, "java.lang.String", "java.lang.Runnable"),
        (8, "java.lang.Object", "java.lang.Comparable"),
        (8, "java.lang.Object", "java.io.Serializable"),
        (8, "java.lang.String", "java.lang.Enum"),
        (8, "java.math.BigInteger", "java.lang.Comparable"),
        (8, "java.util.Date", "java.lang.Comparable"),
        (8, "javax.swing.text.Segment", "java.lang.CharSequence"),
        (8, "example.Row", "java.lang.Comparable"),
        (8, "java.lang.CharSequence", "java.lang.String"),
        (8, "java.lang.Comparable", "java.lang.Integer"),
        (8, "java.lang.CharSequence", "java.lang.StringBuilder"),
        (8, "java.io.Serializable", "java.lang.String"),
        (8, "java.lang.String[]", "java.lang.CharSequence[]"),
        (8, "java.util.EnumSet", "java.util.Collection[]"),
        (8, "int", "java.lang.Comparable"),
        (8, "java.lang.String", "int"),
        (8, "java.lang.Integer<String>", "java.lang.Comparable"),
        (8, "java.util.EnumSet", "java.util.HashSet"),
    ] {
        assert!(
            !platform_interface_argument_widens(release, presented, required),
            "release {release}: {presented} must not widen to {required} from these tables"
        );
    }
}

#[test]
fn the_number_rows_reach_exactly_their_pairs() {
    // One positive per row of `NUMBER_FAMILY`, release 8 the only release it states: the six
    // boxed-number headers and the independently pinned Corretto 8 BigDecimal header.
    for (presented, required) in [
        ("java.lang.Byte", "java.lang.Number"),
        ("java.lang.Short", "java.lang.Number"),
        ("java.lang.Integer", "java.lang.Number"),
        ("java.lang.Long", "java.lang.Number"),
        ("java.lang.Float", "java.lang.Number"),
        ("java.lang.Double", "java.lang.Number"),
        ("java.math.BigDecimal", "java.lang.Number"),
    ] {
        assert!(
            platform_interface_argument_widens(8, presented, required),
            "{presented} must widen to {required} from the boxed-number rows"
        );
    }

    // The refusals the closed set exists for: every release other than 8, unlisted Number
    // children (`BigInteger`, the `java.util.concurrent.atomic` family and `LongAdder`), an
    // unlisted target, reverse/downward directions, and primitive, array and generic shapes
    // no row spells. BigDecimal's presence states only its one pinned direct pair.
    for (release, presented, required) in [
        (7, "java.lang.Integer", "java.lang.Number"),
        (9, "java.lang.Integer", "java.lang.Number"),
        (7, "java.math.BigDecimal", "java.lang.Number"),
        (9, "java.math.BigDecimal", "java.lang.Number"),
        (8, "java.lang.Boolean", "java.lang.Number"),
        (8, "java.lang.Character", "java.lang.Number"),
        (8, "java.lang.String", "java.lang.Number"),
        (8, "java.lang.Object", "java.lang.Number"),
        (8, "java.math.BigInteger", "java.lang.Number"),
        (
            8,
            "java.util.concurrent.atomic.AtomicInteger",
            "java.lang.Number",
        ),
        (
            8,
            "java.util.concurrent.atomic.AtomicLong",
            "java.lang.Number",
        ),
        (
            8,
            "java.util.concurrent.atomic.LongAdder",
            "java.lang.Number",
        ),
        (8, "java.lang.Number", "java.lang.Integer"),
        (8, "java.lang.Number", "java.math.BigDecimal"),
        (8, "java.lang.Number", "java.lang.Comparable"),
        (8, "java.lang.Number", "java.io.Serializable"),
        (8, "java.lang.Number", "java.lang.Object"),
        (8, "java.math.BigDecimal", "java.lang.Comparable"),
        (8, "java.math.BigDecimal", "java.io.Serializable"),
        (8, "java.lang.Integer[]", "java.lang.Number[]"),
        (8, "int", "java.lang.Number"),
        (8, "java.lang.Integer", "int"),
        (8, "java.lang.Integer<String>", "java.lang.Number"),
        (8, "example.Integer", "java.lang.Number"),
    ] {
        assert!(
            !platform_interface_argument_widens(release, presented, required),
            "release {release}: {presented} must not widen to {required} from the boxed rows"
        );
    }
}

#[test]
fn the_temporal_family_and_completable_future_rows_reach_exactly_their_pairs() {
    // One positive per row the 2026-10-06 slice states: the `java.time` Temporal family's
    // fourteen rows and the `CompletableFuture` batch's two, release 8 the only release any
    // table in this function states. The rows are the release-8 `rt.jar` headers the
    // widening-row-sources protocol transcribes, `TemporalAccessor` included (each name's
    // header declares `Temporal`, whose own header declares `TemporalAccessor`).
    for (presented, required) in [
        ("java.time.LocalDateTime", "java.time.temporal.Temporal"),
        (
            "java.time.LocalDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        ("java.time.LocalDate", "java.time.temporal.Temporal"),
        ("java.time.LocalDate", "java.time.temporal.TemporalAccessor"),
        ("java.time.LocalTime", "java.time.temporal.Temporal"),
        ("java.time.LocalTime", "java.time.temporal.TemporalAccessor"),
        ("java.time.Instant", "java.time.temporal.Temporal"),
        ("java.time.Instant", "java.time.temporal.TemporalAccessor"),
        ("java.time.ZonedDateTime", "java.time.temporal.Temporal"),
        (
            "java.time.ZonedDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        ("java.time.OffsetDateTime", "java.time.temporal.Temporal"),
        (
            "java.time.OffsetDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        ("java.time.OffsetTime", "java.time.temporal.Temporal"),
        (
            "java.time.OffsetTime",
            "java.time.temporal.TemporalAccessor",
        ),
        (
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.CompletionStage",
        ),
        (
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.Future",
        ),
    ] {
        assert!(
            platform_interface_argument_widens(8, presented, required),
            "{presented} must widen to {required} from the 2026-10-06 rows"
        );
    }

    // The refusals the closed rows exist for: every release other than 8 (the gate the
    // java.util table states, which these rows share — the pair is a release-8 platform fact),
    // the interface family's other platform implementers the fourteen rows do not name
    // (`java.time.chrono.*`, the adjuster interfaces, the sibling concurrent futures), the
    // interfaces these types implement in fact but the change's rows do not carry
    // (`TemporalAdjuster`), the downward and interface-to-interface directions, and the
    // primitive, array and generic shapes no row spells (the array position is the separate
    // predicate's, and it asks these same rows).
    for (release, presented, required) in [
        (7, "java.time.LocalDateTime", "java.time.temporal.Temporal"),
        (
            9,
            "java.time.LocalDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        (7, "java.time.LocalDate", "java.time.temporal.Temporal"),
        (9, "java.time.OffsetTime", "java.time.temporal.Temporal"),
        (
            8,
            "java.time.LocalDateTime",
            "java.time.temporal.TemporalAdjuster",
        ),
        (
            8,
            "java.time.chrono.JapaneseDate",
            "java.time.temporal.Temporal",
        ),
        (
            8,
            "java.time.chrono.ChronoLocalDate",
            "java.time.temporal.TemporalAccessor",
        ),
        (8, "java.time.LocalDate", "java.time.chrono.ChronoLocalDate"),
        (
            8,
            "java.time.temporal.Temporal",
            "java.time.temporal.TemporalAccessor",
        ),
        (
            8,
            "java.time.temporal.TemporalAccessor",
            "java.time.temporal.Temporal",
        ),
        (8, "java.time.temporal.Temporal", "java.time.LocalDateTime"),
        (
            9,
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.Future",
        ),
        (
            8,
            "java.util.concurrent.ScheduledFuture",
            "java.util.concurrent.CompletionStage",
        ),
        (
            8,
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.RunnableFuture",
        ),
        (
            8,
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.FutureTask",
        ),
        (
            8,
            "java.util.concurrent.Future",
            "java.util.concurrent.CompletionStage",
        ),
        (
            8,
            "java.util.concurrent.CompletionStage",
            "java.util.concurrent.Future",
        ),
        (
            8,
            "java.lang.Object",
            "java.util.concurrent.CompletionStage",
        ),
        (
            8,
            "java.time.LocalDateTime[]",
            "java.time.temporal.Temporal[]",
        ),
        (8, "int", "java.time.temporal.Temporal"),
        (
            8,
            "java.time.LocalDateTime",
            "java.time.LocalDateTime<String>",
        ),
        (8, "example.Stamp", "java.time.temporal.Temporal"),
    ] {
        assert!(
            !platform_interface_argument_widens(release, presented, required),
            "release {release}: {presented} must not widen to {required} from these tables"
        );
    }
}

#[test]
fn platform_array_argument_widening_needs_a_proved_table_component() {
    // The array position of the same tables: the component pair is one of their rows, at any
    // rank the two spellings agree on.
    for (presented, required) in [
        ("java.lang.String[]", "java.lang.CharSequence[]"),
        ("java.lang.String[]", "java.io.Serializable[]"),
        ("java.lang.Integer[]", "java.lang.Comparable[]"),
        ("java.util.EnumSet[]", "java.util.Collection[]"),
        ("java.lang.String[][]", "java.lang.CharSequence[][]"),
        ("java.lang.Integer[][]", "java.lang.Comparable[][]"),
        ("java.nio.CharBuffer[]", "java.lang.CharSequence[]"),
    ] {
        assert!(
            platform_array_argument_widens(8, presented, required),
            "{presented} must widen to {required} from the interface tables"
        );
    }

    // Shapes the array closed set answers on its own (`int[]` to `Object[]`, identical
    // components, arrays to the marker interfaces) state no table row, and the component pair
    // must itself be a row: another release, another interface, a user hierarchy, a rank
    // mismatch or a non-array name keeps the refusal.
    for (release, presented, required) in [
        (9, "java.lang.String[]", "java.lang.CharSequence[]"),
        (7, "java.lang.Integer[]", "java.lang.Comparable[]"),
        (8, "int[]", "java.lang.Object[]"),
        (8, "java.lang.String[]", "java.lang.Object[]"),
        (8, "java.lang.String[]", "java.lang.String[]"),
        (8, "java.lang.String[]", "java.lang.Cloneable"),
        (8, "java.lang.String[]", "java.lang.Runnable[]"),
        (
            8,
            "java.lang.IllegalStateException[]",
            "java.lang.Throwable[]",
        ),
        (8, "java.util.ArrayList[]", "java.util.List[]"),
        (8, "java.io.IOException[]", "java.lang.Exception[]"),
        (8, "example.Child[]", "example.Parent[]"),
        (8, "example.Implementation[]", "example.Interface[]"),
        (8, "java.lang.String[][]", "java.lang.CharSequence[]"),
        (8, "java.lang.String[]", "java.lang.CharSequence[][]"),
        (8, "java.lang.String", "java.lang.CharSequence[]"),
        (8, "java.lang.String[]", "java.lang.CharSequence"),
        (8, "java.lang.String[]", "int[]"),
        (8, "javax.swing.text.Segment[]", "java.lang.CharSequence[]"),
        (8, "java.util.EnumSet", "java.util.Collection"),
    ] {
        assert!(
            !platform_array_argument_widens(release, presented, required),
            "release {release}: {presented} must not widen to {required} from this table"
        );
    }
}

#[test]
fn initializer_reference_widening_reuses_scalar_and_equal_rank_array_facts() {
    use crate::report::{ReferenceRelation, ReferenceRelationInput};

    let presented = "java.util.ArrayList";
    let required = "java.util.List";
    let no_relations = [];
    // This helper consumes caller-supplied use facts; the closed table alone is not a proof.
    assert!(
        !initializer_reference_widens(8, presented, required, 17, &no_relations),
        "a platform table alone is not an initializer proof"
    );
    assert!(!initializer_reference_widens(
        8,
        "java.util.ArrayList[]",
        "java.util.List[]",
        17,
        &no_relations
    ));
    let platform_proof = ReferenceRelationInput {
        relation: ReferenceRelation::PlatformContract { java_release: 8 },
        bci: 17,
        source: presented.to_owned(),
        target: required.to_owned(),
    };
    assert!(initializer_reference_widens(
        8,
        presented,
        required,
        17,
        std::slice::from_ref(&platform_proof)
    ));
    for (source, target) in [
        ("java.lang.Integer", "java.lang.Number"),
        ("java.lang.String", "java.lang.CharSequence"),
        ("java.lang.IllegalStateException", "java.lang.Throwable"),
        ("java.lang.Integer[]", "java.lang.Number[]"),
        ("java.lang.Integer[][]", "java.lang.Number[][]"),
        ("java.lang.String[][]", "java.lang.CharSequence[][]"),
        ("java.util.ArrayList[]", "java.util.List[]"),
        (
            "java.lang.IllegalStateException[][]",
            "java.lang.Throwable[][]",
        ),
    ] {
        let proof = ReferenceRelationInput {
            relation: ReferenceRelation::PlatformContract { java_release: 8 },
            bci: 17,
            source: source.to_owned(),
            target: target.to_owned(),
        };
        assert!(initializer_reference_widens(
            8,
            source,
            target,
            17,
            std::slice::from_ref(&proof)
        ));
    }
    for relation in [
        ReferenceRelation::Unknown,
        ReferenceRelation::Missing,
        ReferenceRelation::Ambiguous,
        ReferenceRelation::Incompatible,
        ReferenceRelation::PlatformContract { java_release: 9 },
    ] {
        let proof = ReferenceRelationInput {
            relation,
            bci: 17,
            source: presented.to_owned(),
            target: required.to_owned(),
        };
        assert!(!initializer_reference_widens(
            8,
            presented,
            required,
            17,
            std::slice::from_ref(&proof)
        ));
    }
    let wrong_bci = ReferenceRelationInput {
        bci: 18,
        ..platform_proof
    };
    assert!(!initializer_reference_widens(
        8,
        presented,
        required,
        17,
        &[wrong_bci]
    ));

    for (release, presented, required) in [
        (8, "java.lang.Number", "java.lang.Integer"),
        (8, "java.lang.String", "java.lang.Runnable"),
        (8, "java.lang.Integer[]", "java.lang.Number[][]"),
        (8, "java.lang.Integer[][]", "java.lang.Number[]"),
        (8, "int[]", "long[]"),
        (8, "int[]", "java.lang.Object[]"),
        (8, "int[][]", "long[][]"),
        (9, "java.lang.Integer", "java.lang.Number"),
        (9, "java.lang.Integer[]", "java.lang.Number[]"),
    ] {
        assert!(
            !initializer_reference_widens(release, presented, required, 17, &no_relations),
            "release {release}: {presented} must not widen to {required}"
        );
    }

    // The array closed set still proves reference arrays to Object where Java's shape says
    // so, while primitive array components themselves remain invariant.
    assert!(initializer_reference_widens(
        8,
        "int[][]",
        "java.lang.Object[]",
        17,
        &no_relations
    ));
}

#[test]
fn initializer_snapshot_widening_requires_the_exact_store_and_full_type_pair() {
    let proof = crate::report::ReferenceRelationInput {
        relation: crate::report::ReferenceRelation::SelectedHeaders,
        bci: 23,
        source: "example.Child[]".to_string(),
        target: "example.Parent[]".to_string(),
    };
    assert!(initializer_reference_widens(
        8,
        "example.Child[]",
        "example.Parent[]",
        23,
        std::slice::from_ref(&proof)
    ));
    assert!(!initializer_reference_widens(
        8,
        "example.Child[]",
        "example.Parent[]",
        24,
        std::slice::from_ref(&proof)
    ));
    assert!(!initializer_reference_widens(
        8,
        "example.Child[]",
        "example.Other[]",
        23,
        std::slice::from_ref(&proof)
    ));
    assert!(!initializer_reference_widens(
        8,
        "example.Parent[]",
        "example.Child[]",
        23,
        &[proof]
    ));
}

fn functional_receiver(kind: ExprKind, presented: Option<Type>, bci: u32) -> Expr {
    let expression = Expr::direct(kind, bci);
    presented.map_or(expression.clone(), |ty| expression.presenting(ty))
}

fn interface_call(owner: &str) -> CallTarget {
    CallTarget::new(
        InvokeKind::Interface,
        owner,
        "apply",
        "(I)Ljava/lang/Object;",
        true,
    )
}

#[test]
fn an_immediate_functional_receiver_is_typed_only_by_its_same_interface_owner() {
    let target_type = Type::Reference("java.util.function.IntUnaryOperator".to_string());
    let kinds = [
        ExprKind::Lambda {
            params: vec![],
            body: crate::ast::LambdaBody::Expression(Box::new(Expr::direct(
                ExprKind::Integer(1),
                10,
            ))),
        },
        ExprKind::MethodReference {
            qualifier: Box::new(Expr::direct(
                ExprKind::Path("java.lang.Math".to_string()),
                11,
            )),
            name: "abs".to_string(),
        },
    ];
    for kind in kinds {
        let receiver = functional_receiver(kind, Some(target_type.clone()), 7);
        let cast = immediate_functional_receiver(
            receiver,
            &interface_call("java/util/function/IntUnaryOperator"),
            15,
        )
        .expect("the factory and interface-call owner state the same spellable type");
        let ExprKind::Cast { ty, value, .. } = cast.kind else {
            panic!("the direct poly expression receives the existing Cast node")
        };
        assert_eq!(ty, target_type);
        assert!(matches!(
            value.kind,
            ExprKind::Lambda { .. } | ExprKind::MethodReference { .. }
        ));
        assert_eq!(cast.origin.primary().bci(), 7);
        assert_eq!(cast.origin.derived().len(), 1);
        assert_eq!(cast.origin.derived()[0].bci(), 15);
        assert_eq!(
            cast.origin.derived()[0].provenance(),
            crate::source_map::Provenance::Derived
        );
    }
}

#[test]
fn an_immediate_functional_receiver_refuses_missing_mismatched_and_unsupported_types() {
    let method_reference = || ExprKind::MethodReference {
        qualifier: Box::new(Expr::direct(
            ExprKind::Path("java.lang.Math".to_string()),
            4,
        )),
        name: "abs".to_string(),
    };
    let int_function = Type::Reference("java.util.function.IntFunction".to_string());

    let missing = functional_receiver(method_reference(), None, 4);
    assert!(
        immediate_functional_receiver(
            missing,
            &interface_call("java/util/function/IntFunction"),
            15
        )
        .expect_err("a missing factory target type refuses the receiver")
        .contains("no verified factory target type")
    );

    let mismatched = functional_receiver(method_reference(), Some(int_function), 4);
    assert!(
        immediate_functional_receiver(
            mismatched,
            &interface_call("java/util/function/IntUnaryOperator"),
            15,
        )
        .expect_err("a different interface owner is not guessed assignable")
        .contains("cannot prove they are the same interface")
    );

    let unspelled = functional_receiver(
        method_reference(),
        Some(Type::Reference("(I)V".to_string())),
        4,
    );
    assert!(
        immediate_functional_receiver(unspelled, &interface_call("(I)V"), 15)
            .expect_err("a method descriptor is not a Java type")
            .contains("cannot spell as a Java type")
    );

    let unsupported_invocation = functional_receiver(
        method_reference(),
        Some(Type::Reference(
            "java.util.function.IntUnaryOperator".to_string(),
        )),
        4,
    );
    let class_method = CallTarget::new(
        InvokeKind::Virtual,
        "java/util/function/IntUnaryOperator",
        "apply",
        "(I)Ljava/lang/Object;",
        false,
    );
    assert!(
        immediate_functional_receiver(unsupported_invocation, &class_method, 15)
            .expect_err("a non-interface owner shape is not treated as an SAM invocation")
            .contains("requires an interface-method reference")
    );
}

#[test]
fn array_store_opcode_matches_the_exact_primitive_component() {
    for component in [Type::Boolean, Type::Byte] {
        assert!(array_store_opcode_matches(
            &component,
            Some(&Type::Int),
            0x54,
        ));
        assert!(!array_store_opcode_matches(
            &component,
            Some(&Type::Int),
            0x4f,
        ));
    }
    for (component, opcode) in [
        (Type::Char, 0x55),
        (Type::Short, 0x56),
        (Type::Int, 0x4f),
        (Type::Long, 0x50),
        (Type::Float, 0x51),
        (Type::Double, 0x52),
    ] {
        let opcode_element = match component {
            Type::Char | Type::Short | Type::Int => Type::Int,
            Type::Long => Type::Long,
            Type::Float => Type::Float,
            Type::Double => Type::Double,
            _ => unreachable!(),
        };
        assert!(array_store_opcode_matches(
            &component,
            Some(&opcode_element),
            opcode,
        ));
        assert!(!array_store_opcode_matches(
            &component,
            Some(&opcode_element),
            if opcode == 0x4f { 0x54 } else { 0x4f },
        ));
    }
    assert!(array_store_opcode_matches(
        &Type::Reference("java.lang.String".to_string()),
        None,
        0x53,
    ));
    assert!(!array_store_opcode_matches(
        &Type::Reference("java.lang.String".to_string()),
        None,
        0x4f,
    ));
}

#[test]
fn a_descriptor_that_states_a_type_is_spelled_as_java_source() {
    // The object form, spelled exactly as it always was: the `L…;` wrapping comes off and the
    // separators become dots.
    assert_eq!(
        spell_reference("Ljava/lang/String;").as_deref(),
        Some("java.lang.String")
    );
    // A pool's own internal name (no wrapping to take off) keeps the same reading, which is what
    // keeps the class-name positions and the declarations spelling the same class the same way.
    assert_eq!(
        spell_reference("java/lang/String").as_deref(),
        Some("java.lang.String")
    );
    // An array descriptor is a type: the element is spelled first, with the object-name rule
    // above, and one `[]` follows per dimension.
    assert_eq!(spell_reference("[B").as_deref(), Some("byte[]"));
    assert_eq!(spell_reference("[Z").as_deref(), Some("boolean[]"));
    assert_eq!(
        spell_reference("[Ljava/lang/String;").as_deref(),
        Some("java.lang.String[]")
    );
    assert_eq!(spell_reference("[[I").as_deref(), Some("int[][]"));
    assert_eq!(
        spell_reference("[[Ljava/lang/String;").as_deref(),
        Some("java.lang.String[][]")
    );
}

#[test]
fn a_name_that_states_no_java_type_is_refused_rather_than_written() {
    // The empty string and a method descriptor are not types.
    assert_eq!(spell_reference(""), None);
    assert_eq!(spell_reference("(I)V"), None);
    // A class type whose name is missing or carries the `;` that would end it earlier.
    assert_eq!(spell_reference("L;"), None);
    assert_eq!(spell_reference("Lfoo;bar;"), None);
    // A bare name is a name and not a descriptor: a class may be called `Lfoo`, so the forms
    // only a truncated descriptor could have are still read as the pool's own spelling.
    assert_eq!(spell_reference("Lfoo").as_deref(), Some("Lfoo"));
}

#[test]
fn reference_spelling_checks_the_same_source_grammar_for_owners_and_descriptors() {
    for (internal, expected) in [
        ("p/𐐀Box", "p.𐐀Box"),
        ("€/x\u{0301}", "€.x\u{0301}"),
        ("_/Lfoo", "_.Lfoo"),
        ("p/Outer$1", "p.Outer$1"),
    ] {
        assert_eq!(spell_reference(internal).as_deref(), Some(expected));
        assert_eq!(
            spell_reference(&format!("L{internal};")).as_deref(),
            Some(expected)
        );
        assert_eq!(
            spell_reference(&format!("[[L{internal};")).as_deref(),
            Some(format!("{expected}[][]").as_str())
        );
    }
    for internal in [
        "p/a-b",
        "class/Box",
        "p/9Box",
        "p/x²",
        "p/a\u{200b}b",
        "p/�",
    ] {
        assert_eq!(spell_reference(internal), None, "{internal}");
        assert_eq!(spell_reference(&format!("L{internal};")), None);
        assert_eq!(spell_reference(&format!("[L{internal};")), None);
        let evidence = field::Evidence {
            bci: 0,
            access: FieldAccess::Read,
            is_static: true,
            owner: JvmBytes::from_unicode(internal),
            name: JvmBytes::from_unicode("value"),
            descriptor: JvmBytes::from_unicode("I"),
        };
        assert_eq!(evidence.spelled_owner(), None);
    }
}

#[test]
fn frame_reference_spelling_decodes_raw_mutf8_before_writing_a_type() {
    let named = |name: Vec<u8>| {
        Value::Ref(RefType::Named {
            name,
            loader: Box::new(jarde_reader::view::LoaderId("app".to_owned())),
        })
    };
    for (raw, expected) in [
        ("p/𐐀Box", "p.𐐀Box"),
        ("Lp/𐐀Box;", "p.𐐀Box"),
        ("[[Lp/𐐀Box;", "p.𐐀Box[][]"),
        ("[I", "int[]"),
    ] {
        assert_eq!(
            value_type(&named(JvmBytes::from_unicode(raw).0)),
            Ok(Some(Type::Reference(expected.to_owned())))
        );
    }
    for raw in [
        b"Lp/\xed\xa0\x81;".as_slice(),
        b"Lp/\xf0\x90\x90\x80;",
        b"Lp/\xef\xbf\xbd;",
        b"Lp/\\uD801;",
    ] {
        assert!(value_type(&named(raw.to_vec())).is_err(), "{raw:?}");
    }
}

#[test]
fn class_literal_qualifiers_are_refused_only_when_the_current_type_shadows_the_root() {
    assert!(!class_literal_path_is_shadowed(
        "java.lang.String",
        Some("String")
    ));
    assert!(class_literal_path_is_shadowed(
        "java.lang.String",
        Some("java")
    ));
    assert!(class_literal_path_is_shadowed(
        "java.lang.String[][]",
        Some("pkg/java")
    ));
    assert!(!class_literal_path_is_shadowed("java", Some("java")));
    assert!(!class_literal_path_is_shadowed("java[][]", Some("java")));
    assert!(!class_literal_path_is_shadowed(
        "ClassLiteralProbe",
        Some("ClassLiteralProbe")
    ));
}

#[test]
fn a_position_converts_what_a_widening_conversion_states_and_nothing_else() {
    // The conversions a compiler writes with no instruction, and which the text therefore has to
    // state: the int-shaped family widened to `int`, and the widenings past it. Every one of them
    // is JLS 5.1.2, and every one of them is *value-faithful*.
    for (presented, required) in [
        (Type::Char, Type::Int),
        (Type::Char, Type::Long),
        (Type::Byte, Type::Int),
        (Type::Short, Type::Int),
        (Type::Byte, Type::Short),
        (Type::Int, Type::Long),
        (Type::Int, Type::Float),
        (Type::Int, Type::Double),
        (Type::Long, Type::Double),
        (Type::Float, Type::Double),
    ] {
        assert_eq!(
            conversion(&presented, &required),
            Conversion::Widening,
            "{presented:?} → {required:?} is a widening primitive conversion"
        );
    }
    // The same type needs nothing, and a reference beside anything is not this mechanism's
    // question: `+`, `append`, an invocation, a return and a write all convert a reference the
    // same way, and which class is assignable to which is a subtype judgment this layer does not
    // make.
    assert_eq!(conversion(&Type::Int, &Type::Int), Conversion::Same);
    assert_eq!(
        conversion(
            &Type::Reference("java.lang.String".to_string()),
            &Type::Reference("java.lang.Object".to_string())
        ),
        Conversion::Same
    );
    assert_eq!(
        conversion(&Type::Reference("java.lang.Object".to_string()), &Type::Int),
        Conversion::Same
    );
    // Nothing this layer's evidence states relates these: `boolean` and any other primitive have
    // no conversion at all (JLS 5.5), and a narrowing is one the layer cannot prove.
    for (presented, required) in [
        (Type::Boolean, Type::Int),
        (Type::Int, Type::Boolean),
        (Type::Boolean, Type::Boolean),
        (Type::Long, Type::Int),
        (Type::Double, Type::Float),
    ] {
        let expected = if presented == required {
            Conversion::Same
        } else {
            Conversion::Unspellable
        };
        assert_eq!(
            conversion(&presented, &required),
            expected,
            "{presented:?} → {required:?}"
        );
    }
}

#[test]
fn explicit_conversion_source_categories_accept_int_family_but_reject_boolean() {
    for presented in [Type::Byte, Type::Char, Type::Short, Type::Int] {
        assert!(
            primitive_conversion_source_matches(&Type::Int, &presented),
            "the JVM int source category accepts `{}`",
            presented.spell()
        );
    }
    for (source, presented) in [
        (Type::Int, Type::Boolean),
        (Type::Long, Type::Int),
        (Type::Long, Type::Float),
        (Type::Float, Type::Long),
        (Type::Double, Type::Float),
        (Type::Float, Type::Boolean),
    ] {
        assert!(
            !primitive_conversion_source_matches(&source, &presented),
            "`{}` is not a valid presented source for the `{}` opcode category",
            presented.spell(),
            source.spell()
        );
    }
    for ty in [Type::Long, Type::Float, Type::Double] {
        assert!(primitive_conversion_source_matches(&ty, &ty));
    }
}

#[test]
fn a_position_writes_an_implicit_widening_as_the_value_itself() {
    fn named(ty: Type) -> Expr {
        Expr::direct(ExprKind::Local("arg0".to_string()), 7).presenting(ty)
    }
    const POSITION: &str = "the `append` at BCI 8 takes `int`";

    // A widening primitive conversion is the **position's** own (P3 2c.29): no instruction runs,
    // and Java widens at the assignment and the `return`, so the text is the value's own. Calls
    // use the descriptor-aware invocation rule above, which may need an explicit cast to preserve
    // overload selection.
    for (presented, required) in [
        (Type::Char, Type::Int),
        (Type::Byte, Type::Short),
        (Type::Int, Type::Long),
        (Type::Float, Type::Double),
    ] {
        let value = named(presented.clone());
        let written = meeting_position(value.clone(), &required, POSITION, Widening::Position)
            .expect("a widening conversion is one the position itself performs");
        assert_eq!(written.kind, value.kind, "{presented:?} → {required:?}");
        assert_eq!(
            written.origin.primary().bci(),
            7,
            "{presented:?} → {required:?}"
        );
        assert_eq!(
            written.presented,
            Some(presented),
            "the value keeps its own type: the position widens it, not the text"
        );
    }

    // A value whose own type the layer states nothing about is written exactly as it was
    // rendered: no mismatch is provable, so nothing is converted.
    let unknown = Expr::direct(ExprKind::Null, 7);
    let written = meeting_position(unknown.clone(), &Type::Int, POSITION, Widening::Position)
        .expect("no evidence");
    assert_eq!(written.kind, unknown.kind);
    assert_eq!(written.presented, None);

    // An `int` constant is taken by the position's own rule (JLS 5.2/5.3): the decimal number in
    // a `byte` or a `short` position, and the character that constant stands for in a `char` one
    // (P3 2c.30) — the spelling a compiler gives the `bipush` of a `char` return.
    let fits = Expr::direct(ExprKind::Integer(65), 7);
    let narrowed = meeting_position(fits.clone(), &Type::Byte, POSITION, Widening::Position)
        .expect("`65` is a `byte` constant");
    assert_eq!(
        narrowed.kind, fits.kind,
        "a `byte` position writes the number"
    );
    let character = meeting_position(fits.clone(), &Type::Char, POSITION, Widening::Position)
        .expect("`65` is a `char` constant");
    assert_eq!(character.presented, Some(Type::Char));
    assert_eq!(character.origin.primary().bci(), 7);
    assert!(
        matches!(&character.kind, ExprKind::Local(text) if text == "'A'"),
        "{:?}",
        character.kind
    );
    // The escapes are the emitter's one table, the same one a `char` `switch` key is written
    // with: the delimiter, the backslash, the controls and the line terminators.
    for (constant, literal) in [
        (0x27, "'\\''"),
        (0x5c, "'\\\\'"),
        (0x0a, "'\\n'"),
        (0x0000, "'\\u0000'"),
        (0x2028, "'\\u2028'"),
        (0xffff, "'\\uffff'"),
    ] {
        let value = Expr::direct(ExprKind::Integer(constant), 7);
        let written = meeting_position(value, &Type::Char, POSITION, Widening::Position)
            .expect("an in-range `int` constant is a `char`");
        assert!(
            matches!(&written.kind, ExprKind::Local(text) if text == literal),
            "{constant}: {:?}",
            written.kind
        );
    }
    // An `int` position keeps the number: the wording of a `char` literal is the `char`
    // position's, and the constant is not narrowed where nothing requires a narrower type.
    let wide = meeting_position(
        Expr::direct(ExprKind::Integer(65), 7),
        &Type::Int,
        POSITION,
        Widening::Position,
    )
    .expect("`65` is an `int`");
    assert_eq!(wide.kind, ExprKind::Integer(65));
    // A constant the type cannot hold is the mismatch it is, and it is refused before any
    // literal is spelled.
    assert!(
        meeting_position(
            Expr::direct(ExprKind::Integer(300), 7),
            &Type::Byte,
            POSITION,
            Widening::Position
        )
        .is_err(),
        "`300` is no `byte`"
    );
    assert!(
        meeting_position(
            Expr::direct(ExprKind::Integer(-1), 7),
            &Type::Char,
            POSITION,
            Widening::Position
        )
        .is_err(),
        "`-1` is no `char`"
    );

    // The refusal names the value's BCI, the type it presents as and the position that requires
    // another one, so the report can be read without the text.
    let message = meeting_position(
        named(Type::Boolean),
        &Type::Int,
        POSITION,
        Widening::Position,
    )
    .expect_err("no conversion relates a `boolean` and an `int`");
    assert!(
        message.contains("BCI 7")
            && message.contains("`boolean`")
            && message.contains("`int`")
            && message.contains("the `append` at BCI 8"),
        "{message}"
    );
}

#[test]
fn a_concatenation_part_states_the_widening_its_own_append_performed() {
    // The other side of [`Widening`] (T5): a part's text is a `+`, and `+` converts an operand by
    // the operand's own type — `"" + c` appends the *character* where the bytecode called
    // `append(I)` and appended the code unit. So this position is one the text itself performs,
    // and the conversion the bytecode performed is written into it.
    fn named(ty: Type) -> Expr {
        Expr::direct(ExprKind::Local("arg0".to_string()), 7).presenting(ty)
    }
    const POSITION: &str = "the `append` at BCI 8 takes `int`";

    let part = meeting_position(named(Type::Char), &Type::Int, POSITION, Widening::Text)
        .expect("`char` meets an `int` part by a widening conversion");
    assert!(
        matches!(part.kind, ExprKind::Cast { ref ty, .. } if *ty == Type::Int),
        "{:?}",
        part.kind
    );
    assert_eq!(part.presented, Some(Type::Int));
    assert_eq!(part.origin.primary().bci(), 7, "the value's own anchor");

    // A part the position has nothing to convert gains nothing, whichever rule the position
    // follows: the conversion is written where one happened and nowhere else.
    let kept = meeting_position(named(Type::Int), &Type::Int, POSITION, Widening::Text)
        .expect("`int` meets `int`");
    assert!(matches!(kept.kind, ExprKind::Local(_)), "{:?}", kept.kind);
}

const TERNARY_CORE_FIXTURE: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-conditional-values/v8/TernaryCore.class");
const NESTED_CONDITIONAL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/nested-conditional-value/original-classes/NestedConditional.class"
);
const INTERMEDIATE_JOIN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/conditional-intermediate-join/ConditionalIntermediateJoin.class"
);
const INTERMEDIATE_UNKNOWN_OPERATION_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-intermediate-join/unknown-operation/ConditionalIntermediateJoin.class"
);
const NESTED_TREE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/nested-tree/NestedTree.class"
);
const NESTED_UNKNOWN_TYPE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/nested-type/NestedType.class"
);
const NESTED_INDEPENDENT_EFFECT_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/nested-independent-effect/NestedIndependentEffect.class"
);
const NESTED_REPEATED_USE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/nested-repeated-use/NestedRepeatedUse.class"
);
const TERNARY_VALUES_FIXTURE: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-conditional-values/v8/TernaryValues.class");
const CONDITIONAL_SWITCH_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/v8/ConditionalBoundarySwitch.class"
);
const SHORT_CIRCUIT_BASE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/proved-java-structure/anonymous-super-dispatch/Base.class"
);
const SHORT_CIRCUIT_DOUBLE_WRITE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/short-circuit-double-write/Base.class"
);
const SHORT_CIRCUIT_SHARED_TRUE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/short-circuit-shared-true/SharedTrueShortCircuit.class"
);
const SHORT_CIRCUIT_CHAIN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/short-circuit-chain-shared-true/ChainOrField.class"
);
const MIXED_SHORT_CIRCUIT_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-field/MixedBooleanField.class"
);
const MIXED_SHORT_CIRCUIT_RETURN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-return/MixedLocalReturn.class"
);
const MIXED_SHORT_CIRCUIT_INT_RETURN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-int-return/MixedIntReturn.class"
);
const CF04_NESTED_INT_FIXTURE: &[u8] =
    include_bytes!("../../../../../tests/fixtures/cf04-nested-int/cf04/TernaryCases.class");
const CF04_NESTED_INT_NEGATIVE_FIXTURE: &[u8] =
    include_bytes!("../../../../../tests/fixtures/cf04-nested-int/cf04/Negative.class");
const MIXED_SHORT_CIRCUIT_ARGUMENT_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-argument/MixedBooleanArgument.class"
);
const MIXED_SHORT_CIRCUIT_LOCAL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-local/MixedBooleanLocal.class"
);
const MIXED_SHORT_CIRCUIT_INSTANCE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-instance-field/MixedShortCircuitField.class"
);
const MIXED_SHORT_CIRCUIT_INSTANCE_CONTROLS_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-instance-field/MixedInstanceControls.class"
);
const MIXED_SHORT_CIRCUIT_ARGUMENT_CONTROLS_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-argument-controls/MixedArgumentControls.class"
);
const SHORT_CIRCUIT_SHARED_TRUE_DUPLICATE_PHI_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/short-circuit-shared-true-controls/SharedTrueDuplicatePhi.class"
);
const SHORT_CIRCUIT_SHARED_TRUE_NON_BOOLEAN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/short-circuit-shared-true-controls/SharedTrueNonBoolean.class"
);
const SHORT_CIRCUIT_LOCAL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-conditional-values/short-circuit-local/LocalShortCircuit.class"
);
const SHORT_CIRCUIT_RETURN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-boolean-short-circuit-return/v8/BoolValue.class"
);
const LOOP_TRANSFERS_FIXTURE: &[u8] =
    include_bytes!("../../../../../tests/fixtures/p3-loop-transfers/v8/OuterContinue.class");
const EXCEPTION_IF_JOIN_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/changes/preserve-proved-if-arm-join-origins/results/exception-join-case-root-v1/classes/ifjoin/ExceptionIfJoin.class"
);
const COMPOUND_STATEMENT_CONDITIONS_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/changes/recover-proved-compound-statement-conditions/results/complete-runtime-baseline-root-v1/observed/original-bytecode/CompoundStatementConditions.class"
);
const PROVED_ASSIGNMENT_CONDITION_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/java8/assignment-condition-widening/upstream-debug/TestLoopConditionInvoke$TestCls.class"
);
/// Runs the real JVM IR and region producers, then asks only this proof about their output.
fn fixture_conditional_attempt(
    class: &[u8],
    name: &str,
    descriptor: &str,
) -> (
    Region,
    ConditionalValueAttempt,
    Option<(u32, u32)>,
    crate::region::Recovered,
    crate::report::RecoveryReport,
) {
    let (region, ordinary, producer_bcis, recovered, report, _) =
        fixture_value_attempts(class, name, descriptor, None);
    (region, ordinary, producer_bcis, recovered, report)
}

fn fixture_value_attempts(
    class: &[u8],
    name: &str,
    descriptor: &str,
    short_region: Option<&Region>,
) -> (
    Region,
    ConditionalValueAttempt,
    Option<(u32, u32)>,
    crate::region::Recovered,
    crate::report::RecoveryReport,
    ShortCircuitValueAttempt,
) {
    let (region, ordinary, producer_bcis, recovered, report, short, _, _, _) =
        fixture_value_attempts_with_tree(class, name, descriptor, short_region, None);
    (region, ordinary, producer_bcis, recovered, report, short)
}

fn fixture_conditional_tree_attempt(
    class: &[u8],
    name: &str,
    descriptor: &str,
) -> (
    Region,
    ConditionalValueAttempt,
    crate::report::RecoveryReport,
    Option<ConditionalTreeProof>,
) {
    let (region, ordinary, _, _, report, _, tree, _, _) =
        fixture_value_attempts_with_tree(class, name, descriptor, None, None);
    (region, ordinary, report, tree)
}

type FixtureValueAttemptsWithTree = (
    Region,
    ConditionalValueAttempt,
    Option<(u32, u32)>,
    crate::region::Recovered,
    crate::report::RecoveryReport,
    ShortCircuitValueAttempt,
    Option<ConditionalTreeProof>,
    IntermediateJoinAttempt,
    Vec<(u32, Vec<SsaUse>)>,
);

fn fixture_value_attempts_with_tree(
    class: &[u8],
    name: &str,
    descriptor: &str,
    short_region: Option<&Region>,
    mutate_region: Option<fn(&mut Region)>,
) -> FixtureValueAttemptsWithTree {
    fixture_value_attempts_with_tree_observing(
        class,
        name,
        descriptor,
        short_region,
        mutate_region,
        |_, _, _, _, _, _, _, _, _, _, _, _| {},
    )
}

fn fixture_value_attempts_with_tree_observing(
    class: &[u8],
    name: &str,
    descriptor: &str,
    short_region: Option<&Region>,
    mutate_region: Option<fn(&mut Region)>,
    inspect: impl FnOnce(
        &crate::region::Recovered,
        &CanonicalCfg,
        &SsaTable,
        &Operations,
        &jarde_reader::classfile::MethodCodeFacts,
        &[jarde_reader::classfile::CpEntryFacts],
        &[jarde_reader::classfile::BootstrapMethodFacts],
        Option<&jarde_reader::model::JvmBytes>,
        &[jarde_reader::model::JvmString],
        Option<&[jarde_reader::classfile::MemberHeader]>,
        &crate::concat::Plan,
        &mut Budget,
    ),
) -> FixtureValueAttemptsWithTree {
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

    let mut budget = Budget::new(jarde_reader::budget::Limits {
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
    });
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("the permanent fixture opens as a class");
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(class).to_hex().to_string()),
            length: u64::try_from(class.len()).expect("fixture length fits u64"),
        },
        variant: PhysicalVariant::Base,
    };
    let method = PhysicalMethodId {
        owner: definition,
        name: JvmBytes(name.as_bytes().to_vec()),
        descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
    };
    let domain = LoadDomain {
        loader: LoaderId("app".to_string()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let environment = ResolutionEnvironment {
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
    };
    let request = MethodAnalysisRequest {
        environment,
        method,
        stages: AnalysisStage::ALL.to_vec(),
    };
    let analysis = analyze_method_ir(&[snapshot], &request, &mut budget)
        .expect("the fixture method completes its IR analysis");
    let ir = analysis.ir();
    let canonical = ir.canonical().expect("the method publishes its graph");
    let ssa = ir.ssa().expect("the method publishes SSA");
    let code = ir.code().expect("the method publishes its decode");
    let operations = Operations::of(code, ir.constant_pool());
    let chains = crate::concat::plan_four_conditional_strings(
        ssa,
        canonical,
        &operations,
        &FieldCopies::default(),
        &mut budget,
    )
    .expect("the fixture concat plan builds");
    let view = crate::normal_flow::NormalFlowView::build(canonical, &mut budget)
        .expect("the bounded normal-flow view builds");
    let recovered = crate::region::recover(
        crate::region::RegionRecoveryInput {
            canonical,
            view: &view,
            ssa,
            operations: &operations,
            pool: ir.constant_pool(),
            chains: &chains,
            sites: &crate::init::Sites::empty(),
            code,
            method_synchronized: Some(false),
            return_is_boolean: return_type(descriptor)
                .is_some_and(|ty| matches!(ty, crate::ast::Type::Boolean)),
            profile: &crate::pass::JAVA_8,
            guarded_type_switch: None,
        },
        &mut budget,
    )
    .expect("the fixture region tree is bounded");
    inspect(
        &recovered,
        canonical,
        ssa,
        &operations,
        code,
        ir.constant_pool(),
        ir.bootstrap_methods(),
        ir.direct_super_class(),
        ir.direct_interfaces(),
        ir.class_methods(),
        &chains,
        &mut budget,
    );
    let candidate = recovered
        .regions
        .iter()
        .find(|region| matches!(region, Region::If { .. }))
        .or_else(|| recovered.regions.first())
        .expect("the method has a region");
    let mut candidate = candidate.clone();
    if let Some(mutate_region) = mutate_region {
        mutate_region(&mut candidate);
    }
    let attempt = prove_conditional_value(&candidate, canonical, ssa, &operations, &mut budget)
        .expect("the bounded conditional proof completes");
    let tree_attempt =
        prove_conditional_tree_value(&candidate, canonical, ssa, &operations, &mut budget)
            .expect("the bounded conditional tree proof completes");
    let intermediate_attempt =
        prove_intermediate_join_value(&candidate, canonical, ssa, &operations, &mut budget)
            .expect("the bounded intermediate join proof completes");
    let stack_phi_uses = ssa
        .phis()
        .iter()
        .filter(|phi| matches!(phi.slot(), Slot::Stack(_)))
        .map(|phi| (phi.block().bci(), ssa.value(phi.value()).uses().to_vec()))
        .collect();
    if name == "run"
        && let Region::If {
            join: Some(join), ..
        } = &candidate
    {
        let stack_phis: Vec<_> = ssa
            .phis()
            .iter()
            .filter(|phi| {
                phi.block() == join
                    && matches!(phi.slot(), Slot::Stack(_))
                    && phi.inputs().len() == 3
            })
            .collect::<Vec<_>>();
        let [phi] = stack_phis.as_slice() else {
            panic!("the repeated-use fixture has one three-input stack Phi at {join:?}");
        };
        assert_eq!(join.bci(), 21);
        let uses = ssa.value(phi.value()).uses();
        assert_eq!(uses.len(), 3);
        assert_eq!(
            uses.iter().map(|usage| usage.bci()).collect::<Vec<_>>(),
            vec![None, None, Some(30)],
            "the joined value has two carried-phi uses and one final consumer"
        );
        assert!(tree_attempt.is_none());
    }
    let short_candidate = recovered
        .regions
        .iter()
        .find(|region| matches!(region, Region::ShortCircuitValue { .. }))
        .unwrap_or(&candidate);
    let short_attempt = prove_short_circuit_value(
        short_region.unwrap_or(short_candidate),
        canonical,
        ssa,
        &operations,
        return_type(descriptor).as_ref(),
        &mut budget,
    )
    .expect("the bounded short-circuit proof completes");
    let producer_bcis = match &attempt {
        ConditionalValueAttempt::Proved(proof) => {
            let producer_bci = |value| match ssa.value(value).def() {
                Definition::Instruction { bci, .. } => Some(*bci),
                _ => None,
            };
            producer_bci(proof.when_true).zip(producer_bci(proof.when_false))
        }
        ConditionalValueAttempt::Refused(_) => None,
    };
    let mut method_facts = crate::facts::MethodFacts::new(
        name,
        descriptor,
        if (name == "<init>" && descriptor == "(Ljava/lang/String;I)V")
            || matches!(
                descriptor,
                "(ZZZ)I" | "(ILNestedType$Left;LNestedType$Right;)Ljava/lang/Object;"
            )
        {
            3
        } else if matches!(
            descriptor,
            "(ZZ)V" | "(II)Z" | "(ILjava/lang/StringBuilder;)I"
        ) {
            2
        } else {
            u16::from(!descriptor.starts_with("()"))
        },
    );
    if name == "<init>" && descriptor == "(Ljava/lang/String;I)V" {
        method_facts = method_facts.with_access_flags(0x0001).with_declaring_class(
            crate::facts::DeclaringClass::new("ConstructorPairProbe", 0x0031),
        );
    }
    let facts = crate::facts::RecoveryFacts::new(method_facts);
    let request = crate::report::RecoveryRequest::new(
        ir,
        &facts,
        crate::pass::JAVA_8,
        jarde_reader::view::RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: jarde_reader::view::LayoutMode::Generic,
        },
    )
    .with_evidence(crate::evidence::RecoveryEvidenceRequest::all());
    let report = crate::report::recover(&request, &mut budget);
    (
        candidate,
        attempt,
        producer_bcis,
        recovered,
        report,
        short_attempt,
        tree_attempt,
        intermediate_attempt,
        stack_phi_uses,
    )
}

fn compound_test_budget(analysis_steps: u64) -> Budget {
    Budget::new(jarde_reader::budget::Limits {
        analysis_steps,
        ir_edges: 1 << 25,
        ir_items: 1 << 25,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    })
}

#[allow(clippy::too_many_arguments)]
fn compound_test_builder<'a>(
    canonical: &'a CanonicalCfg,
    ssa: &'a SsaTable,
    code: &'a jarde_reader::classfile::MethodCodeFacts,
    operations: &'a Operations,
    pool: &'a [jarde_reader::classfile::CpEntryFacts],
    bootstrap: &'a [jarde_reader::classfile::BootstrapMethodFacts],
    direct_super_class: Option<&'a jarde_reader::model::JvmBytes>,
    direct_interfaces: &'a [jarde_reader::model::JvmString],
    class_methods: Option<&'a [jarde_reader::classfile::MemberHeader]>,
    chains: &'a crate::concat::Plan,
    regions: &'a [Region],
    names: &'a NameTable,
    reuse: &'a reuse::Plan,
    parameter_types: &'a BTreeMap<u16, Type>,
    sites: &'a crate::init::Sites,
    fields: &'a field::Plan,
    array_initializers: &'a ArrayInitializers,
    field_copies: &'a FieldCopies,
    prologues: &'a crate::init::Prologues,
    enums: &'a crate::enumswitch::Plan,
    parameters: u16,
    return_type: Option<Type>,
    declaring_class: Option<&'a str>,
    setup_budget: &mut Budget,
    budget: &'a mut Budget,
) -> Builder<'a> {
    let mut declarations = declarations(
        regions,
        canonical,
        ssa,
        operations,
        names,
        reuse,
        parameters,
        false,
        declaring_class,
        parameter_types,
        return_type.as_ref(),
        fields,
        &[],
        code,
        sites,
        8,
        &[],
        None,
        setup_budget,
    )
    .expect("the fixture declaration plan completes");
    let local_assignments = prove_local_assignments(
        regions,
        ssa,
        operations,
        LocalAssignmentMethodEnv {
            names,
            reuse,
            parameters,
            parameter_types,
        },
        &mut declarations,
        setup_budget,
    )
    .expect("the fixture local assignment plan completes");
    let mut instructions = BTreeMap::new();
    let mut block_of = BTreeMap::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            instructions.insert(instruction.bci(), instruction);
            block_of.insert(instruction.bci(), block.block().clone());
        }
    }
    Builder {
        canonical,
        ssa,
        regions,
        code,
        operations,
        pool,
        bootstrap,
        profile: crate::pass::JAVA_8,
        runtime_release: 8,
        parameters,
        has_receiver: false,
        parameter_types,
        return_type,
        names,
        reuse,
        chains,
        field_copies,
        members: None,
        member_inner_targets: &[],
        typed_functional_target: None,
        interface_super_calls: &[],
        reference_overload_calls: &[],
        reference_relations: &[],
        declared_types: None,
        captured_outer_reads: &[],
        outer_super_calls: &[],
        direct_super_init_calls: &[],
        source_names: crate::names::SourceClassNames::default(),
        pool_spelled_members: false,
        declaring_class,
        direct_super_class,
        direct_interfaces,
        class_methods,
        class_fields: None,
        bridge: None,
        sites,
        prologues,
        fields,
        array_initializers,
        enums,
        allow_array_constructor_method_references: false,
        compounds: CompoundAssignments::default(),
        unit_field_updates: UnitFieldUpdates::default(),
        static_prefix_return: None,
        long_assignment_result: None,
        write_accessor_assignment: None,
        assignment_result_refused: false,
        postfix: PostfixUpdates::default(),
        snapshot_quote: BTreeSet::new(),
        snapshots_rendered: BTreeSet::new(),
        local_assignments,
        assignment_presentations: BTreeMap::new(),
        field_chain_refused: BTreeSet::new(),
        instructions,
        block_of,
        budget,
        declared: BTreeSet::new(),
        chained_firsts: BTreeMap::new(),
        undeclared: BTreeSet::new(),
        stmts: Vec::new(),
        iterator_declaration_consumers: Vec::new(),
        statements: 0,
        ragged: false,
        lambdas: Vec::new(),
        array_constructor_sites: Vec::new(),
        lambda_params: BTreeSet::new(),
        accessors: Vec::new(),
        deferred: Vec::new(),
        binding_plans: BTreeMap::new(),
        copy_inputs: BTreeMap::new(),
        forward_conditional_carries: BTreeMap::new(),
        guarded_return_exits: BTreeMap::new(),
        binding_rejections: BTreeMap::new(),
        bindings: BTreeMap::new(),
        binding_refused: BTreeSet::new(),
        synthetic_names: BTreeSet::new(),
        declarations,
        increments: OnceCell::new(),
        pops: OnceCell::new(),
        clause_parameters: BTreeSet::new(),
        settled: BTreeSet::new(),
        lambdas_presented: 0,
        lambda_refusals: Vec::new(),
        accessors_presented: 0,
        accessor_refusals: Vec::new(),
        conditional_values: BTreeMap::new(),
        conditional_branches: BTreeMap::new(),
        compound_condition_refusals: BTreeMap::new(),
        compound_conditions_ready: BTreeSet::new(),
        compound_refused_producers: BTreeSet::new(),
        short_circuit_statements: BTreeMap::new(),
        two_exit_returns: BTreeMap::new(),
        short_circuit_operands: BTreeSet::new(),
        loop_headers: Vec::new(),
        labeled_loop_headers: BTreeSet::new(),
        loop_labels: BTreeMap::new(),
        switch_depth: 0,
        switch_break_targets: Vec::new(),
        body_span: None,
        nested_pair: None,
        finally_return: None,
        finally_inline_saved_return: false,
        abrupt_dead_save: None,
        finally_skip_bcis: BTreeSet::new(),
        multi_return_finally: None,
        segmented_null_lead: None,
        finally_catch_pop: None,
        shared_finally: None,
        type_switch_bindings: Vec::new(),
    }
}

fn compound_trial_state(builder: &Builder<'_>) -> String {
    format!(
        "stmts={:?}; statements={}; bindings={:?}; plans={:?}; rejections={:?}; deferred={:?}; presentations={:?}; snapshots={:?}; quote={:?}; synthetic={:?}; declared={:?}; field_refused={:?}; binding_refused={:?}; conditional_values={:?}; conditional_branches={:?}; compound_refusals={:?}; compound_ready={:?}; compound_refused={:?}; nested={:?}",
        builder.stmts,
        builder.statements,
        builder.bindings,
        builder.binding_plans,
        builder.binding_rejections,
        builder.deferred,
        builder.assignment_presentations,
        builder.snapshots_rendered,
        builder.snapshot_quote,
        builder.synthetic_names,
        builder.declared,
        builder.field_chain_refused,
        builder.binding_refused,
        builder.conditional_values,
        builder.conditional_branches,
        builder.compound_condition_refusals,
        builder.compound_conditions_ready,
        builder.compound_refused_producers,
        builder.nested_pair.as_ref().map(|pair| pair.engaged_once),
    )
}

#[test]
fn exception_only_finally_builder_restores_every_budget_stop() {
    for (class, method_name, descriptor, local_parameter) in [
        (
            include_bytes!(
                "../../../../../tests/fixtures/recover-exception-only-finally-completion/v8/ExceptionOnlyFinally.class"
            )
            .as_slice(),
            "tryThrowsFinallyRuns",
            "()I",
            false,
        ),
        (
            include_bytes!(
                "../../../../../tests/fixtures/recover-exception-only-finally-completion/v8/ExceptionOnlyLocal.class"
            )
            .as_slice(),
            "run",
            "(Ljava/lang/RuntimeException;)I",
            true,
        ),
    ] {
        let (header_analysis, _) = analyze_test_method(class, method_name, descriptor, 8);
        let class_fields = header_analysis.ir().class_fields();
        fixture_value_attempts_with_tree_observing(
            class,
            method_name,
            descriptor,
            None,
            None,
            |recovered,
         canonical,
         ssa,
         operations,
         code,
         pool,
         bootstrap,
         direct_super_class,
         direct_interfaces,
         class_methods,
         chains,
         _| {
            let guards: Vec<_> = recovered
                .regions
                .iter()
                .enumerate()
                .filter(|(_, region)| {
                    matches!(region, Region::Guard { plan, .. }
                        if matches!(plan.shape(), guard::Shape::Finally {
                            completion: guard::FinallyCompletion::Throws { .. }, ..
                        }))
                })
                .collect();
            assert_eq!(guards.len(), 1, "the physical method owns one Throws guard");
            let (guard_index, region) = guards[0];
            let path = child(&[], u32::try_from(guard_index).unwrap());

            let parameters = if local_parameter { 1 } else { 0 };
            let method = crate::facts::MethodFacts::new(
                method_name,
                descriptor,
                parameters,
            )
            .with_access_flags(0x0009);
            let parameter_types = method.parameter_types();
            let mut setup = compound_test_budget(1 << 25);
            let owner = if local_parameter { "ExceptionOnlyLocal" } else { "ExceptionOnlyFinally" };
            let declaring = crate::facts::DeclaringClass::new(owner, 0x0021);
            let fields = field::plan(
                ssa,
                operations,
                &|_| None,
                field::FieldPlanContext {
                    declaring: Some(&declaring),
                    method_name: method.raw_name().0.as_slice(),
                    method_descriptor: method.raw_descriptor().0.as_slice(),
                    class_fields,
                    superclass_writes: &[],
                    declared_types: None,
                },
                &mut setup,
            )
            .expect("the actual fixture field accesses are proved");
            let field_copies = FieldCopies::default();
            let prologues = crate::init::Prologues::none();
            let enums = crate::enumswitch::Plan::empty();
            let mut arrays = ArrayInitializers::prove_with_composition(
                ssa,
                operations,
                &fields,
                None,
                &mut setup,
            )
            .unwrap();
            let sites = crate::init::sites_after_array_composition(
                crate::init::SitesContext {
                    ssa,
                    operations,
                    chains,
                    reserved: chains.owned(),
                    fields: &fields,
                    member_targets: &[],
                    method: &method,
                    code,
                },
                &mut arrays,
                &mut setup,
            )
            .unwrap();
            let resources = resource_slots(&recovered.regions);
            let reuse = crate::reuse::plan(
                ssa,
                canonical,
                operations,
                &recovered.regions,
                crate::reuse::ReuseSlotInputs {
                    slots: code.max_locals,
                    parameters,
                    debug: &[],
                    resources: &resources,
                },
                &mut setup,
            )
            .unwrap();
            let names = NameTable::build(parameters, code.max_locals, reuse.evidence());

            macro_rules! builder_with {
                ($budget:expr) => {{
                    let mut builder = compound_test_builder(
                        canonical,
                        ssa,
                        code,
                        operations,
                        pool,
                        bootstrap,
                        direct_super_class,
                        direct_interfaces,
                        class_methods,
                        chains,
                        &recovered.regions,
                        &names,
                        &reuse,
                        &parameter_types,
                        &sites,
                        &fields,
                        &arrays,
                        &field_copies,
                        &prologues,
                        &enums,
                        parameters,
                        Some(Type::Int),
                        Some(if local_parameter {
                            "ExceptionOnlyLocal"
                        } else {
                            "ExceptionOnlyFinally"
                        }),
                        &mut setup,
                        $budget,
                    );
                    builder.prepare_conditional_regions(&recovered.regions, None).unwrap();
                    builder.prepare_deferred_bindings().unwrap();
                    builder.declare_at(&[]).unwrap();
                    builder
                }};
            }

            let mut successful_budget = compound_test_budget(1 << 25);
            let mut successful = builder_with!(&mut successful_budget);
            successful.region(region, &path).unwrap();
            let try_statement = successful.stmts.last().expect("the guard emits a Try");
            let StmtKind::Try {
                body,
                finally_body: Some(cleanup),
                ..
            } = &try_statement.kind
            else {
                panic!("{method_name}: the Throws guard emits the original body and cleanup, got {:#?}", successful.stmts);
            };
            assert!(matches!(
                body.last().map(|statement| &statement.kind),
                Some(StmtKind::Throw { .. })
            ));
            assert!(!body.is_empty());
            assert!(!cleanup.is_empty());
            let body_pushes = body.len() as u64;
            let cleanup_pushes = cleanup.len() as u64;
            let expected_ats = [
                body.first().unwrap().origin.primary().bci(),
                cleanup.first().unwrap().origin.primary().bci(),
                try_statement.origin.primary().bci(),
            ];
            drop(successful);

            for (ir_items, expected_at) in [
                (0, expected_ats[0]),
                (body_pushes, expected_ats[1]),
                (body_pushes + cleanup_pushes, expected_ats[2]),
            ] {
                let mut budget = compound_test_budget(1 << 25);
                let mut builder = builder_with!(&mut budget);
                let before = format!("{:?}", builder.finally_checkpoint());
                let mut limits = builder.budget.limits().clone();
                limits.ir_items = ir_items;
                *builder.budget = Budget::new(limits);
                let stop = builder.region(region, &path).unwrap_err();
                assert!(matches!(
                    &stop,
                    StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::IrItems,
                        at: Some(at),
                        ..
                    } if *at == expected_at
                ), "ir_items={ir_items}, expected BCI {expected_at}: {stop:?}");
                assert_eq!(
                    format!("{:?}", builder.finally_checkpoint()),
                    before,
                    "all finally checkpoint state returns to its pre-trial value at BCI {expected_at}"
                );
                assert!(builder.body_span.is_none());
                assert!(builder.finally_return.is_none());
                assert!(builder.multi_return_finally.is_none());
                assert!(builder.segmented_null_lead.is_none());
                assert!(builder.finally_catch_pop.is_none());
                assert!(builder.shared_finally.is_none());
            }

            // Inject one declaration only to exercise the real declare_at push/failure
            // boundary. Declaration analysis is not under test.
            let mut budget = compound_test_budget(1 << 25);
            let mut builder = builder_with!(&mut budget);
            let variable = (0..code.max_locals)
                .map(LocalVariable::whole)
                .find(|variable| builder.names.text(*variable).is_some())
                .expect("the handler's captured slot has a rendered local name");
            // The consumer relation is append-only speculative state: a child rollback
            // restores the prior prefix without cloning the whole relation vector.
            builder.iterator_declaration_consumers.push((variable, 777));
            let checkpoint = builder.finally_checkpoint();
            builder
                .iterator_declaration_consumers
                .extend([(variable, 778), (variable, 779)]);
            builder.restore_finally(checkpoint);
            assert_eq!(builder.iterator_declaration_consumers, vec![(variable, 777)]);
            let anchor = match region {
                Region::Guard { plan, .. } => plan.body().0,
                _ => unreachable!(),
            };
            builder
                .declarations
                .at_region
                .entry(path.clone())
                .or_default()
                .push(HoistedDeclaration {
                    variable,
                    ty: Type::Int,
                    at: anchor,
                });
            let before = format!("{:?}", builder.finally_checkpoint());
            let mut limits = builder.budget.limits().clone();
            limits.ir_items = 0;
            *builder.budget = Budget::new(limits);
            assert!(matches!(
                builder.region(region, &path),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::IrItems,
                    at: Some(_),
                    ..
                })
            ));
            assert_eq!(format!("{:?}", builder.finally_checkpoint()), before);

            if local_parameter {
                let mut budget = compound_test_budget(1 << 25);
                let mut builder = builder_with!(&mut budget);
                let parameter = LocalVariable::whole(0);
                let parameter_name = builder
                    .names
                    .text(parameter)
                    .expect("the parameter has a source-rendered name")
                    .to_owned();
                builder.undeclared.insert(parameter_name);
                let before = builder.finally_checkpoint();
                builder.region(region, &path).unwrap();
                assert!(builder.ragged);
                assert_eq!(builder.stmts.len(), 1);
                assert!(matches!(
                    builder.stmts[0].kind,
                    StmtKind::Fallback { .. }
                ));
                assert!(!builder.stmts.iter().any(|statement| matches!(
                    statement.kind,
                    StmtKind::Try { .. }
                )));
                let mut expected = before;
                expected.ragged = true;
                expected.statements += 1;
                expected.stmts.push(builder.stmts[0].clone());
                assert_eq!(
                    format!("{:?}", builder.finally_checkpoint()),
                    format!("{expected:?}"),
                    "the injected undeclared parameter refuses the whole Throws guard after rollback"
                );
            }
        },
    );
    }
}

#[test]
fn saved_return_structured_finally_builder_restores_every_budget_stop() {
    let class = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
    );
    let (header_analysis, _) = analyze_test_method(class, "run", "()I", 8);
    let class_fields = header_analysis.ir().class_fields();
    fixture_value_attempts_with_tree_observing(
        class,
        "run",
        "()I",
        None,
        None,
        |recovered,
         canonical,
         ssa,
         operations,
         code,
         pool,
         bootstrap,
         direct_super_class,
         direct_interfaces,
         class_methods,
         chains,
         _| {
            let guards: Vec<_> = recovered
                .regions
                .iter()
                .enumerate()
                .filter(|(_, region)| {
                    matches!(region, Region::Guard { plan, .. }
                    if matches!(plan.shape(), guard::Shape::Finally {
                        completion: guard::FinallyCompletion::SavedReturn { .. }, ..
                    }))
                })
                .collect();
            assert_eq!(
                guards.len(),
                1,
                "the physical method owns one saved-return Guard"
            );
            let (guard_index, region) = guards[0];
            let path = child(&[], u32::try_from(guard_index).unwrap());
            let (save_bci, return_bci) = match region {
                Region::Guard { plan, .. } => match plan.shape() {
                    guard::Shape::Finally {
                        completion: guard::FinallyCompletion::SavedReturn { save, returns },
                        ..
                    } => (*save, *returns),
                    _ => unreachable!(),
                },
                _ => unreachable!(),
            };
            let method = crate::facts::MethodFacts::new("run", "()I", 0).with_access_flags(0x0009);
            let parameter_types = method.parameter_types();
            let mut setup = compound_test_budget(1 << 25);
            let declaring = crate::facts::DeclaringClass::new("ImplicitCleanup", 0x0021);
            let fields = field::plan(
                ssa,
                operations,
                &|_| None,
                field::FieldPlanContext {
                    declaring: Some(&declaring),
                    method_name: method.raw_name().0.as_slice(),
                    method_descriptor: method.raw_descriptor().0.as_slice(),
                    class_fields,
                    superclass_writes: &[],
                    declared_types: None,
                },
                &mut setup,
            )
            .expect("the fixture field accesses are proved");
            let field_copies = FieldCopies::default();
            let prologues = crate::init::Prologues::none();
            let enums = crate::enumswitch::Plan::empty();
            let mut arrays = ArrayInitializers::prove_with_composition(
                ssa, operations, &fields, None, &mut setup,
            )
            .unwrap();
            let sites = crate::init::sites_after_array_composition(
                crate::init::SitesContext {
                    ssa,
                    operations,
                    chains,
                    reserved: chains.owned(),
                    fields: &fields,
                    member_targets: &[],
                    method: &method,
                    code,
                },
                &mut arrays,
                &mut setup,
            )
            .unwrap();
            let resources = resource_slots(&recovered.regions);
            let reuse = crate::reuse::plan(
                ssa,
                canonical,
                operations,
                &recovered.regions,
                crate::reuse::ReuseSlotInputs {
                    slots: code.max_locals,
                    parameters: 0,
                    debug: &[],
                    resources: &resources,
                },
                &mut setup,
            )
            .unwrap();
            let names = NameTable::build(0, code.max_locals, reuse.evidence());
            macro_rules! budgeted_builder {
                ($budget:expr) => {{
                    let mut builder = compound_test_builder(
                        canonical,
                        ssa,
                        code,
                        operations,
                        pool,
                        bootstrap,
                        direct_super_class,
                        direct_interfaces,
                        class_methods,
                        chains,
                        &recovered.regions,
                        &names,
                        &reuse,
                        &parameter_types,
                        &sites,
                        &fields,
                        &arrays,
                        &field_copies,
                        &prologues,
                        &enums,
                        0,
                        Some(Type::Int),
                        Some("ImplicitCleanup"),
                        &mut setup,
                        $budget,
                    );
                    builder
                        .prepare_conditional_regions(&recovered.regions, None)
                        .unwrap();
                    builder.prepare_deferred_bindings().unwrap();
                    builder.declare_at(&[]).unwrap();
                    builder
                }};
            }

            let mut enough = compound_test_budget(1 << 25);
            let mut successful = budgeted_builder!(&mut enough);
            successful.region(region, &path).unwrap();
            assert_eq!(successful.stmts.len(), 1);
            let StmtKind::Try {
                body,
                finally_body: Some(cleanup),
                ..
            } = &successful.stmts[0].kind
            else {
                panic!(
                    "saved-return Guard emits one structured Try: {:#?}",
                    successful.stmts
                );
            };
            fn collect_returns(statements: &[Stmt], returns: &mut Vec<(u32, Vec<u32>)>) {
                for statement in statements {
                    if matches!(&statement.kind, StmtKind::Return { value: Some(_) }) {
                        returns.push((
                            statement.origin.primary().bci(),
                            statement.origin.bcis().into_iter().collect(),
                        ));
                    }
                    if let StmtKind::If {
                        then_body,
                        else_body,
                        ..
                    } = &statement.kind
                    {
                        collect_returns(then_body, returns);
                        collect_returns(else_body, returns);
                    }
                }
            }
            let mut returns = Vec::new();
            collect_returns(body, &mut returns);
            assert_eq!(
                returns.len(),
                1,
                "the protected subtree owns one saved return"
            );
            assert_eq!(returns[0].0, return_bci);
            assert_ne!(
                save_bci, return_bci,
                "the Guard records a distinct saved-value store"
            );
            assert_eq!(cleanup.len(), 1, "the fixture cleanup call is emitted once");

            // These anchors come from the frozen fixture's actual AST: its saved return is
            // nested in the protected `if`, cleanup is the finally body's call, and the last
            // anchor is the enclosing Try. The charge order is collected below from real
            // Builder runs because recursive region walking pushes children before their parent.
            let StmtKind::If {
                then_body,
                else_body,
                ..
            } = &body[0].kind
            else {
                panic!("the protected subtree is not the fixture's structured if: {body:#?}");
            };
            assert!(!then_body.is_empty(), "protected child block is empty");
            let saved_return = else_body
                .last()
                .expect("saved-return branch ends in return");
            assert!(matches!(
                &saved_return.kind,
                StmtKind::Return { value: Some(_) }
            ));
            let protected_child_bci = then_body[0].origin.primary().bci();
            let protected_if_bci = body[0].origin.primary().bci();
            let saved_return_bci = saved_return.origin.primary().bci();
            let cleanup_bci = cleanup[0].origin.primary().bci();
            let try_bci = successful.stmts[0].origin.primary().bci();
            assert_eq!(saved_return_bci, return_bci);
            assert_eq!(
                protected_child_bci, 7,
                "the frozen run() child call is at BCI 7"
            );
            assert_eq!(
                protected_if_bci, 3,
                "the frozen run() conditional branch is at BCI 3"
            );
            assert_eq!(
                save_bci, 19,
                "the frozen run() saved local store is at BCI 19"
            );
            assert_eq!(
                saved_return_bci, 24,
                "the frozen run() saved return is at BCI 24"
            );
            assert_eq!(
                cleanup_bci, 20,
                "the frozen run() cleanup call is at BCI 20"
            );
            assert_eq!(
                try_bci, 0,
                "the frozen run() protected range starts at BCI 0"
            );
            assert_ne!(save_bci, saved_return_bci);
            drop(successful);

            let mut observed_stops = Vec::new();
            let mut completed = false;
            for allowance in 0..=64_u64 {
                let mut budget = compound_test_budget(1 << 25);
                let mut builder = budgeted_builder!(&mut budget);
                let before = format!("{:?}", builder.finally_checkpoint());
                let mut limits = builder.budget.limits().clone();
                limits.ir_items = allowance;
                *builder.budget = Budget::new(limits);
                match builder.region(region, &path) {
                    Err(
                        stop @ StopReason::Budget {
                            dimension: jarde_reader::budget::BudgetDimension::IrItems,
                            at: Some(at),
                            ..
                        },
                    ) => {
                        observed_stops.push(at);
                        assert_eq!(
                            format!("{:?}", builder.finally_checkpoint()),
                            before,
                            "FinallyCheckpoint restores at ir_items={allowance}, stop BCI {at}"
                        );
                        assert!(
                            !builder
                                .stmts
                                .iter()
                                .any(|statement| matches!(statement.kind, StmtKind::Try { .. })),
                            "a failed trial leaves no partial Try at BCI {at}: {stop:?}"
                        );
                    }
                    Ok(()) => {
                        assert_eq!(builder.stmts.len(), 1);
                        assert!(matches!(builder.stmts[0].kind, StmtKind::Try { .. }));
                        completed = true;
                        break;
                    }
                    Err(stop) => panic!(
                        "unexpected stop during IrItems sweep at allowance {allowance}: {stop:?}"
                    ),
                }
            }
            assert!(
                completed,
                "the IrItems sweep must reach the full structured Try"
            );
            assert!(
                observed_stops.contains(&protected_child_bci),
                "sweep did not stop in the protected child block: {observed_stops:?}"
            );
            assert!(
                observed_stops.contains(&saved_return_bci),
                "sweep did not stop inside the saved-return branch: {observed_stops:?}"
            );
            assert!(
                observed_stops.contains(&protected_if_bci),
                "sweep did not stop at the protected if: {observed_stops:?}"
            );
            assert!(
                observed_stops.contains(&cleanup_bci),
                "sweep did not stop in cleanup: {observed_stops:?}"
            );
            assert!(
                observed_stops.contains(&try_bci),
                "sweep did not stop at the enclosing Try: {observed_stops:?}"
            );
        },
    );
}

#[test]
fn failed_forward_carry_declarations_restore_the_original_whole_value_refusal() {
    use jarde_reader::budget::CancellationToken;
    use jarde_reader::ledger::{
        LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Debug)]
    struct CancelFirstCharge {
        charges: AtomicUsize,
        token: CancellationToken,
    }
    impl LedgerObserver for CancelFirstCharge {
        fn entry(&self, site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
            if matches!(site, LedgerSite::Charge(_)) {
                self.charges.fetch_add(1, Ordering::SeqCst);
                self.token.cancel();
            }
        }
        fn refusal(
            &self,
            _site: LedgerSite,
            _dimension: Option<jarde_reader::budget::BudgetDimension>,
        ) {
        }
    }
    let class = include_bytes!(
        "../../../../../tests/fixtures/carry-dependency/javac8/CarryDependencyProbe.class"
    );
    fixture_value_attempts_with_tree_observing(
        class,
        "referenceConsumer",
        "(Z)V",
        None,
        None,
        |recovered,
         canonical,
         ssa,
         operations,
         code,
         pool,
         bootstrap,
         direct_super_class,
         direct_interfaces,
         class_methods,
         chains,
         _| {
            let method = crate::facts::MethodFacts::new("referenceConsumer", "(Z)V", 1)
                .with_access_flags(0x0009);
            let parameter_types = method.parameter_types();
            let fields = field::Plan::empty();
            let field_copies = FieldCopies::default();
            let mut setup = compound_test_budget(1 << 25);
            let mut arrays = ArrayInitializers::prove_with_composition(
                ssa, operations, &fields, None, &mut setup,
            )
            .unwrap();
            let sites = crate::init::sites_after_array_composition(
                crate::init::SitesContext {
                    ssa,
                    operations,
                    chains,
                    reserved: chains.owned(),
                    fields: &fields,
                    member_targets: &[],
                    method: &method,
                    code,
                },
                &mut arrays,
                &mut setup,
            )
            .unwrap();
            let resources = resource_slots(&recovered.regions);
            let reuse = crate::reuse::plan(
                ssa,
                canonical,
                operations,
                &recovered.regions,
                crate::reuse::ReuseSlotInputs {
                    slots: code.max_locals,
                    parameters: 1,
                    debug: &[],
                    resources: &resources,
                },
                &mut setup,
            )
            .unwrap();
            let names = NameTable::build(1, code.max_locals, reuse.evidence());
            let prologues = crate::init::Prologues::none();
            let enums = crate::enumswitch::Plan::empty();
            let ConditionalValueAttempt::Proved(proof) = prove_conditional_value(
                &recovered.regions[0],
                canonical,
                ssa,
                operations,
                &mut setup,
            )
            .unwrap() else {
                panic!("the physical diamond is proved");
            };
            let value = ssa
                .values_with_ids()
                .find_map(|(value, facts)| {
                    matches!(facts.def(), Definition::Instruction { bci: 3, .. }).then_some(value)
                })
                .unwrap();
            let carry = prove_forward_conditional_carry(
                value,
                &recovered.regions,
                Some(proof.phi),
                ForwardCarryIr {
                    canonical,
                    ssa,
                    operations,
                    code,
                },
                &mut setup,
            )
            .unwrap()
            .expect("the real integer producer has a bounded carry");
            assert_eq!(ssa.value(value).uses().len(), 3);
            for failure in 0..3 {
                let mut budget = compound_test_budget(1 << 25);
                let mut builder = compound_test_builder(
                    canonical,
                    ssa,
                    code,
                    operations,
                    pool,
                    bootstrap,
                    direct_super_class,
                    direct_interfaces,
                    class_methods,
                    chains,
                    &recovered.regions,
                    &names,
                    &reuse,
                    &parameter_types,
                    &sites,
                    &fields,
                    &arrays,
                    &field_copies,
                    &prologues,
                    &enums,
                    5,
                    Some(Type::Reference("java.lang.String".to_owned())),
                    Some("CompoundStatementConditions"),
                    &mut setup,
                    &mut budget,
                );
                let plan = BindingPlan {
                    value,
                    producer: 3,
                    anchor: 3,
                    name: "savedCarry".to_owned(),
                };
                builder
                    .forward_conditional_carries
                    .insert(value, carry.clone());
                match failure {
                    0 => {
                        builder.binding_refused.insert(value);
                    }
                    1 => {
                        let mut untyped = Expr::direct(ExprKind::Integer(5), 3);
                        untyped.presented = None;
                        builder.conditional_values.insert(value, untyped);
                    }
                    2 => {
                        builder.conditional_values.insert(
                            value,
                            Expr::direct(ExprKind::Local("missingCarryInput".to_owned()), 3)
                                .presenting(Type::Int),
                        );
                        builder.undeclared.insert("missingCarryInput".to_owned());
                    }
                    _ => unreachable!(),
                }
                let engaged = builder.bind_value(plan).unwrap();
                assert!(
                    !builder.forward_conditional_carries.contains_key(&value),
                    "failure case {failure}"
                );
                assert!(!builder.bindings.contains_key(&value));
                assert!(
                    !builder
                        .stmts
                        .iter()
                        .any(|statement| matches!(&statement.kind,
                    StmtKind::Declare { name, .. } if name == "savedCarry"))
                );
                match failure {
                    // Cases 0 and 1 fail before any statement lands, on a plan whose value a
                    // forward conditional carry admitted. The carry's own proof is what put
                    // the value on the save list, so the failure keeps the carry's primary
                    // reason through `refuse_carry_binding` — the same refusal channel a
                    // committed plan's failure takes in case 2 — instead of the traceless
                    // withdrawal, which stays the non-carry plan's shape alone.
                    // (2026-11-08: this replaces the two-state gate's traceless pre-push
                    // withdrawal for carry plans, flipped by the arbitration against
                    // tests/structured_list_generic_bodies.rs::
                    // failed_carry_receiver_assignment_keeps_the_primary_and_quotes_the_whole_method
                    // — the whole-method quote that contract asserts is exactly this
                    // channel's output, so the pre-push and post-push carry failures are
                    // symmetric through it. A non-carry plan still abandons itself
                    // tracelessly, keeping a dead consumer chain's baseline per-instruction
                    // refusals.) Case 0's pre-inserted mark is the mark this channel
                    // re-inserts.
                    0 | 1 => {
                        assert!(engaged, "failure case {failure}");
                        assert!(builder.binding_refused.contains(&value));
                        assert!(builder.deferred.contains(&(value, 3)));
                        assert!(
                            builder
                                .stmts
                                .iter()
                                .any(|statement| matches!(&statement.kind,
                            StmtKind::Fallback { reason, .. } if value_level_refusal(reason)
                                && reason.contains("has 3 consumers"))),
                            "failure case {failure}"
                        );
                    }
                    // Case 2 fails after the `Declare` was pushed: the run is committed to
                    // the text it wrote, so the half-commit protection marks the value
                    // refused and quotes the whole-plan refusal beside it.
                    _ => {
                        assert!(engaged, "failure case {failure}");
                        assert!(builder.binding_refused.contains(&value));
                        assert!(builder.deferred.contains(&(value, 3)));
                        assert!(
                            builder
                                .stmts
                                .iter()
                                .any(|statement| matches!(&statement.kind,
                            StmtKind::Fallback { reason, .. } if value_level_refusal(reason)
                                && reason.contains("has 3 consumers"))),
                            "failure case {failure}"
                        );
                    }
                }
            }
            for cancellation in [false, true] {
                let mut budget = compound_test_budget(1 << 25);
                let mut builder = compound_test_builder(
                    canonical,
                    ssa,
                    code,
                    operations,
                    pool,
                    bootstrap,
                    direct_super_class,
                    direct_interfaces,
                    class_methods,
                    chains,
                    &recovered.regions,
                    &names,
                    &reuse,
                    &parameter_types,
                    &sites,
                    &fields,
                    &arrays,
                    &field_copies,
                    &prologues,
                    &enums,
                    5,
                    Some(Type::Reference("java.lang.String".to_owned())),
                    Some("CompoundStatementConditions"),
                    &mut setup,
                    &mut budget,
                );
                builder
                    .prepare_conditional_regions(&recovered.regions, None)
                    .unwrap();
                assert!(matches!(
                    builder.conditional_branches.values().next(),
                    Some(ConditionalBranchPlan::Folded(_))
                ));
                let mut limits = builder.budget.limits().clone();
                let token = CancellationToken::new();
                let observer = Arc::new(CancelFirstCharge {
                    charges: AtomicUsize::new(0),
                    token: token.clone(),
                });
                if cancellation {
                    *builder.budget = Budget::with_cancellation_token(limits, token);
                    builder.budget.with_ledger(
                        OperationLedger::new(builder.budget).with_observer(observer.clone()),
                        UsageOwner::Methods,
                    );
                } else {
                    limits.ir_items = 0;
                    *builder.budget = Budget::new(limits);
                }
                let before = builder.stmts.clone();
                let stop = builder.prepare_deferred_bindings().unwrap_err();
                if cancellation {
                    assert_eq!(stop, StopReason::Cancelled { at: None });
                    assert_eq!(observer.charges.load(Ordering::SeqCst), 1);
                } else {
                    assert!(matches!(
                        stop,
                        StopReason::Budget {
                            dimension: jarde_reader::budget::BudgetDimension::IrItems,
                            at: None,
                            ..
                        }
                    ));
                }
                assert_eq!(builder.stmts, before);
                assert!(builder.forward_conditional_carries.is_empty());
                assert!(builder.binding_plans.is_empty());
                assert!(builder.binding_rejections.is_empty());
                assert!(builder.bindings.is_empty());
            }
        },
    );
}

fn seed_compound_trial(builder: &mut Builder<'_>, bci: u32, owned: &BTreeSet<u32>) {
    builder.stmts.push(Stmt::new(
        StmtKind::Expr(Expr::direct(ExprKind::Integer(777), bci)),
        OriginSet::new(Origin::direct(bci)),
    ));
    builder.statements = 1;
    builder.assignment_presentations.insert(u32::MAX, 3);
    builder.snapshot_quote.insert(u32::MAX);
    builder
        .synthetic_names
        .insert("compoundSentinel".to_owned());
    let value = builder
        .ssa
        .values_with_ids()
        .find(|(_, value)| {
            !matches!(value.def(), Definition::Instruction { bci, .. } if owned.contains(bci))
                && value
                    .uses()
                    .iter()
                    .all(|use_| use_.bci().is_none_or(|at| !owned.contains(&at)))
        })
        .map(|(id, _)| id)
        .or_else(|| builder.ssa.values_with_ids().next().map(|(id, _)| id))
        .expect("fixture has an SSA value");
    builder.bindings.insert(
        value,
        Binding {
            name: "compoundSentinel".to_owned(),
            ty: Type::Reference("java.lang.String".to_owned()),
            anchor: bci,
        },
    );
    builder.binding_plans.insert(
        u32::MAX,
        BindingPlan {
            value,
            anchor: bci,
            producer: u32::MAX,
            name: "compoundSentinel".to_owned(),
        },
    );
    builder.deferred.push((value, u32::MAX));
}

fn assert_compound_budget_stop(stop: &StopReason, limit: u64, owned: &BTreeSet<u32>) {
    match stop {
        StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            written: 0,
            limit: actual_limit,
            at: Some(at),
            ..
        } => {
            assert_eq!(*actual_limit, limit);
            assert!(
                owned.contains(at),
                "stop BCI {at} belongs to the real compound region"
            );
            assert_eq!(*at, 59, "the pinned final condition test owns this Stop");
        }
        other => panic!("expected the exact AnalysisSteps stop, got {other:?}"),
    }
}

#[test]
fn compound_builder_proof_and_emission_stops_restore_the_trial() {
    let descriptor = "(ZZZZLjava/lang/StringBuilder;)Ljava/lang/String;";
    let (_, _, _, _, _, _, _, _, _) = fixture_value_attempts_with_tree_observing(
        COMPOUND_STATEMENT_CONDITIONS_FIXTURE,
        "test",
        descriptor,
        None,
        None,
        |recovered,
         canonical,
         ssa,
         operations,
         code,
         pool,
         bootstrap,
         direct_super_class,
         direct_interfaces,
         class_methods,
         chains,
         _| {
            let mut compound = None;
            for region in &recovered.regions {
                collect_guards(region, &mut |candidate| {
                    if matches!(candidate, Region::CompoundIf { .. }) {
                        assert!(compound.replace(candidate.clone()).is_none());
                    }
                });
            }
            let compound = compound.expect("the real fixture recovers one CompoundIf");
            let Region::CompoundIf {
                prefix,
                tests,
                condition,
                ..
            } = &compound
            else {
                unreachable!()
            };
            let root = tests.first().expect("the recovered condition has a root");
            let actual_paths = region_paths(&recovered.regions);
            let compound_path = actual_paths
                .paths
                .get(&root.block)
                .cloned()
                .expect("the root test block has its production lexical path");
            assert_eq!(
                compound_path,
                vec![0],
                "the fixture's CompoundIf is top-level root[0]"
            );
            assert!(matches!(
                recovered.regions.first(),
                Some(Region::CompoundIf { tests, .. })
                    if tests.first().is_some_and(|test| test.branch_bci == root.branch_bci)
            ));
            let owned: BTreeSet<u32> = compound
                .blocks()
                .into_iter()
                .filter_map(|block| ssa.block(block))
                .flat_map(|block| block.instructions().iter().map(SsaInstruction::bci))
                .collect();
            assert!([26, 37, 48, 59].iter().all(|bci| owned.contains(bci)));

            let method =
                crate::facts::MethodFacts::new("test", descriptor, 5).with_access_flags(0x0009);
            let parameter_types = method.parameter_types();
            let fields = field::Plan::empty();
            let field_copies = FieldCopies::default();
            let array_context = crate::init::ArrayCompositionContext {
                chains,
                reserved: chains.owned(),
                member_targets: &[],
                method: &method,
                code,
            };
            let mut setup_budget = compound_test_budget(1 << 25);
            let mut arrays = ArrayInitializers::prove_with_composition(
                ssa,
                operations,
                &fields,
                Some(&array_context),
                &mut setup_budget,
            )
            .expect("fixture array plan completes");
            let sites = crate::init::sites_after_array_composition(
                crate::init::SitesContext {
                    ssa,
                    operations,
                    chains,
                    reserved: chains.owned(),
                    fields: &fields,
                    member_targets: &[],
                    method: &method,
                    code,
                },
                &mut arrays,
                &mut setup_budget,
            )
            .expect("fixture construction sites complete");
            let resources = resource_slots(&recovered.regions);
            let reuse = crate::reuse::plan(
                ssa,
                canonical,
                operations,
                &recovered.regions,
                crate::reuse::ReuseSlotInputs {
                    slots: code.max_locals,
                    parameters: 5,
                    debug: &[],
                    resources: &resources,
                },
                &mut setup_budget,
            )
            .expect("fixture reuse plan completes");
            let names = NameTable::build(5, code.max_locals, reuse.evidence());
            let prologues = crate::init::Prologues::none();
            let enums = crate::enumswitch::Plan::empty();
            let mut high_budget = compound_test_budget(1 << 25);
            let mut high_setup = compound_test_budget(1 << 25);
            let mut high = compound_test_builder(
                canonical,
                ssa,
                code,
                operations,
                pool,
                bootstrap,
                direct_super_class,
                direct_interfaces,
                class_methods,
                chains,
                &recovered.regions,
                &names,
                &reuse,
                &parameter_types,
                &sites,
                &fields,
                &arrays,
                &field_copies,
                &prologues,
                &enums,
                5,
                Some(Type::Reference("java.lang.String".to_owned())),
                Some("CompoundStatementConditions"),
                &mut high_setup,
                &mut high_budget,
            );
            seed_compound_trial(&mut high, root.branch_bci, &owned);
            let before = compound_trial_state(&high);
            high.prepare_compound_condition(prefix, tests, condition, root.branch_bci)
                .unwrap_or_else(|failure| match failure {
                    ValueRenderFailure::Refusal(reason) => {
                        panic!("the actual compound preflight refused: {reason}")
                    }
                    ValueRenderFailure::Stop(stop) => {
                        panic!("the actual compound preflight stopped: {stop:?}")
                    }
                });
            let proof_usage = high.budget.usage().analysis_steps;
            eprintln!(
                "[compound-stop-test] proof_usage={proof_usage} root_bci={}",
                root.branch_bci
            );
            assert_eq!(proof_usage, 52, "pin the measured compound preflight cost");
            assert_eq!(
                compound_trial_state(&high),
                before,
                "successful prepare restores trial state"
            );

            let proof_limit = proof_usage - 1;
            assert_eq!(proof_limit, 51);
            let mut proof_budget = compound_test_budget(proof_limit);
            let mut proof_setup = compound_test_budget(1 << 25);
            let mut proof_stop_builder = compound_test_builder(
                canonical,
                ssa,
                code,
                operations,
                pool,
                bootstrap,
                direct_super_class,
                direct_interfaces,
                class_methods,
                chains,
                &recovered.regions,
                &names,
                &reuse,
                &parameter_types,
                &sites,
                &fields,
                &arrays,
                &field_copies,
                &prologues,
                &enums,
                5,
                Some(Type::Reference("java.lang.String".to_owned())),
                Some("CompoundStatementConditions"),
                &mut proof_setup,
                &mut proof_budget,
            );
            seed_compound_trial(&mut proof_stop_builder, root.branch_bci, &owned);
            let before = compound_trial_state(&proof_stop_builder);
            let stop = proof_stop_builder
                .prepare_compound_condition(prefix, tests, condition, root.branch_bci)
                .expect_err("usage minus one stops inside the real preflight");
            let stop = match stop {
                ValueRenderFailure::Stop(stop) => stop,
                ValueRenderFailure::Refusal(reason) => {
                    panic!("preflight refused instead of stopping: {reason}")
                }
            };
            assert_compound_budget_stop(&stop, proof_limit, &owned);
            eprintln!(
                "[compound-stop-test] proof_stop_usage={} stop={stop:?}",
                proof_stop_builder.budget.usage().analysis_steps
            );
            assert_eq!(
                proof_stop_builder.budget.usage().analysis_steps,
                51,
                "the failed proof charge retains the exact admitted usage"
            );
            assert_eq!(compound_trial_state(&proof_stop_builder), before);

            let mut emission_budget = compound_test_budget(1 << 25);
            let mut emission_setup = compound_test_budget(1 << 25);
            let mut emission = compound_test_builder(
                canonical,
                ssa,
                code,
                operations,
                pool,
                bootstrap,
                direct_super_class,
                direct_interfaces,
                class_methods,
                chains,
                &recovered.regions,
                &names,
                &reuse,
                &parameter_types,
                &sites,
                &fields,
                &arrays,
                &field_copies,
                &prologues,
                &enums,
                5,
                Some(Type::Reference("java.lang.String".to_owned())),
                Some("CompoundStatementConditions"),
                &mut emission_setup,
                &mut emission_budget,
            );
            seed_compound_trial(&mut emission, root.branch_bci, &owned);
            emission
                .prepare_compound_condition(prefix, tests, condition, root.branch_bci)
                .unwrap_or_else(|failure| match failure {
                    ValueRenderFailure::Refusal(reason) => {
                        panic!("emission preflight refused: {reason}")
                    }
                    ValueRenderFailure::Stop(stop) => {
                        panic!("emission preflight stopped: {stop:?}")
                    }
                });
            emission.compound_conditions_ready.insert(root.branch_bci);
            let prepared_usage = emission.budget.usage().analysis_steps;
            let emitted_start = emission.stmts.len();
            emission
                .region(&compound, &compound_path)
                .expect("the actual compound emitter completes at high budget");
            let total_usage = emission.budget.usage().analysis_steps;
            eprintln!(
                "[compound-stop-test] emission_prepared_usage={prepared_usage} emission_total_usage={total_usage} root_bci={}",
                root.branch_bci
            );
            assert_eq!(
                prepared_usage, 52,
                "preflight cost matches its independent pin"
            );
            assert_eq!(total_usage, 68, "pin the measured CompoundIf emission cost");
            let emitted = &emission.stmts[emitted_start..];
            assert!(
                emitted
                    .iter()
                    .any(|statement| matches!(statement.kind, StmtKind::If { .. })),
                "high-budget emission must publish a structured If"
            );
            assert!(
                !contains_fallback(emitted),
                "high-budget structured output has no fallback"
            );
            let emission_limit = total_usage - 1;
            assert_eq!(emission_limit, 67);

            let mut stopped_emission_budget = compound_test_budget(emission_limit);
            let mut stopped_emission_setup = compound_test_budget(1 << 25);
            let mut stopped_emission = compound_test_builder(
                canonical,
                ssa,
                code,
                operations,
                pool,
                bootstrap,
                direct_super_class,
                direct_interfaces,
                class_methods,
                chains,
                &recovered.regions,
                &names,
                &reuse,
                &parameter_types,
                &sites,
                &fields,
                &arrays,
                &field_copies,
                &prologues,
                &enums,
                5,
                Some(Type::Reference("java.lang.String".to_owned())),
                Some("CompoundStatementConditions"),
                &mut stopped_emission_setup,
                &mut stopped_emission_budget,
            );
            seed_compound_trial(&mut stopped_emission, root.branch_bci, &owned);
            stopped_emission
                .prepare_compound_condition(prefix, tests, condition, root.branch_bci)
                .unwrap_or_else(|failure| match failure {
                    ValueRenderFailure::Refusal(reason) => {
                        panic!("emitter-stop preflight refused: {reason}")
                    }
                    ValueRenderFailure::Stop(stop) => {
                        panic!("emitter-stop preflight stopped: {stop:?}")
                    }
                });
            stopped_emission
                .compound_conditions_ready
                .insert(root.branch_bci);
            let before = compound_trial_state(&stopped_emission);
            let stop = stopped_emission
                .region(&compound, &compound_path)
                .expect_err("usage minus one stops inside compound emission");
            assert_compound_budget_stop(&stop, emission_limit, &owned);
            eprintln!(
                "[compound-stop-test] emission_stop_usage={} stop={stop:?}",
                stopped_emission.budget.usage().analysis_steps
            );
            assert_eq!(
                stopped_emission.budget.usage().analysis_steps,
                67,
                "the failed emission charge retains the exact admitted usage"
            );
            assert_eq!(compound_trial_state(&stopped_emission), before);

            // Deterministic cooperative-cancel coverage: preflight completes, then the real
            // emitter is called after cancellation. This does not claim asynchronous
            // cancellation while a charge loop is already running.
            let mut cancel_budget = compound_test_budget(1 << 25);
            let mut cancel_setup = compound_test_budget(1 << 25);
            let mut cancelled = compound_test_builder(
                canonical,
                ssa,
                code,
                operations,
                pool,
                bootstrap,
                direct_super_class,
                direct_interfaces,
                class_methods,
                chains,
                &recovered.regions,
                &names,
                &reuse,
                &parameter_types,
                &sites,
                &fields,
                &arrays,
                &field_copies,
                &prologues,
                &enums,
                5,
                Some(Type::Reference("java.lang.String".to_owned())),
                Some("CompoundStatementConditions"),
                &mut cancel_setup,
                &mut cancel_budget,
            );
            seed_compound_trial(&mut cancelled, root.branch_bci, &owned);
            cancelled
                .prepare_compound_condition(prefix, tests, condition, root.branch_bci)
                .unwrap_or_else(|failure| match failure {
                    ValueRenderFailure::Refusal(reason) => {
                        panic!("cancel trial preflight refused: {reason}")
                    }
                    ValueRenderFailure::Stop(stop) => {
                        panic!("cancel trial preflight stopped: {stop:?}")
                    }
                });
            cancelled.compound_conditions_ready.insert(root.branch_bci);
            let before = compound_trial_state(&cancelled);
            // Cancel after prepare has completed and immediately before entering region();
            // this is not an asynchronous cancellation injected during emitter work.
            let token = cancelled.budget.cancellation_token();
            token.cancel();
            let stop = cancelled
                .region(&compound, &compound_path)
                .expect_err("the real emitter polls the cancelled request");
            assert_eq!(stop, StopReason::Cancelled { at: Some(0) });
            assert_eq!(cancelled.budget.usage().analysis_steps, 52);
            assert_eq!(compound_trial_state(&cancelled), before);
        },
    );
}

#[test]
fn if_arm_nested_loop_entry_origin_uses_real_transfer_and_edge_facts() {
    fn probe(
        class: &[u8],
        expected_opcode: Option<u8>,
    ) -> (
        Vec<(u32, u32, u32)>,
        crate::report::RecoveryReport,
        bool,
        bool,
    ) {
        let mut proofs = Vec::new();
        let mut exercised_stops = false;
        let mut saw_effect_prefix = false;
        let (_, _, _, _, report, _, _, _, _) = fixture_value_attempts_with_tree_observing(
            class,
            "test",
            "([I[I)V",
            None,
            None,
            |recovered, canonical, ssa, operations, code, _, _, _, _, _, _, _| {
                for root in &recovered.regions {
                    collect_guards(root, &mut |candidate| {
                        let Region::If {
                            branch_bci,
                            then_arm,
                            else_arm,
                            ..
                        } = candidate
                        else {
                            return;
                        };
                        for arm in [then_arm.as_ref(), else_arm.as_ref()] {
                            if expected_opcode.is_none()
                                && let Region::Sequence { regions } = arm
                                && let [Region::Straight { blocks }, Region::Loop { .. }, ..] =
                                    regions.as_slice()
                                && let [gateway] = blocks.as_slice()
                                && let Some(block) = ssa.block(gateway)
                                && let [first, last] = block.instructions()
                                && matches!(
                                    operations.get(first.bci()),
                                    Some(Operation::Increment { .. })
                                )
                                && matches!(operations.get(last.bci()), Some(Operation::Transfer))
                            {
                                saw_effect_prefix = true;
                                let mut budget = child_array_test_budget();
                                assert!(matches!(
                                    nonempty_if_nested_loop_entry_transfer(
                                        arm,
                                        canonical,
                                        ssa,
                                        operations,
                                        &mut budget,
                                    ),
                                    Ok(None)
                                ));
                            }

                            let mut budget = child_array_test_budget();
                            let Ok(Some(bci)) = nonempty_if_nested_loop_entry_transfer(
                                arm,
                                canonical,
                                ssa,
                                operations,
                                &mut budget,
                            ) else {
                                continue;
                            };
                            let Region::Sequence { regions } = arm else {
                                unreachable!("a proved arm is a sequence");
                            };
                            let Region::Loop { header, .. } = &regions[1] else {
                                unreachable!("a proved gateway is adjacent to a loop");
                            };
                            let raw = code
                                .instructions
                                .iter()
                                .find(|instruction| instruction.bci == bci)
                                .expect("the transfer is a physical Code instruction");
                            if let Some(expected) = expected_opcode {
                                assert_eq!(raw.opcode, expected);
                            }
                            proofs.push((*branch_bci, bci, header.bci()));

                            if !exercised_stops {
                                let edge_count = u64::try_from(canonical.edges().len())
                                    .expect("edge count fits u64");
                                assert!(edge_count > 0);

                                let mut edge_limits = child_array_test_budget().limits().clone();
                                edge_limits.ir_edges = edge_count - 1;
                                let mut edge_stopped = Budget::new(edge_limits);
                                assert!(matches!(
                                    nonempty_if_nested_loop_entry_transfer(
                                        arm, canonical, ssa, operations, &mut edge_stopped,
                                    ),
                                    Err(StopReason::Budget {
                                        dimension: jarde_reader::budget::BudgetDimension::IrEdges,
                                        at: Some(at),
                                        ..
                                    }) if at == bci
                                ));
                                assert_eq!(edge_stopped.usage().ir_edges, 0);

                                let mut origin_limits = child_array_test_budget().limits().clone();
                                origin_limits.ir_edges = edge_count;
                                origin_limits.ir_items = 0;
                                let mut origin_stopped = Budget::new(origin_limits);
                                assert!(matches!(
                                    nonempty_if_nested_loop_entry_transfer(
                                        arm, canonical, ssa, operations, &mut origin_stopped,
                                    ),
                                    Err(StopReason::Budget {
                                        dimension: jarde_reader::budget::BudgetDimension::IrItems,
                                        at: Some(at),
                                        ..
                                    }) if at == bci
                                ));
                                assert_eq!(origin_stopped.usage().ir_edges, edge_count);
                                assert_eq!(origin_stopped.usage().ir_items, 0);

                                let mut cancelled = child_array_test_budget();
                                cancelled.cancellation_token().cancel();
                                assert!(matches!(
                                    nonempty_if_nested_loop_entry_transfer(
                                        arm, canonical, ssa, operations, &mut cancelled,
                                    ),
                                    Err(StopReason::Cancelled { at: Some(at) }) if at == bci
                                ));
                                // Cancellation is observed before any edge charge.
                                assert_eq!(cancelled.usage().ir_edges, 0);
                                exercised_stops = true;
                            }
                        }
                    });
                }
            },
        );
        (proofs, report, saw_effect_prefix, exercised_stops)
    }

    let (original, original_report, _, original_stops) = probe(
        include_bytes!(
            "../../../../../tests/fixtures/cf08-if-loop-entry/original/loops/TestLoopRestore2.class"
        ),
        Some(0xa7),
    );
    let (wide, wide_report, _, wide_stops) = probe(
        include_bytes!(
            "../../../../../tests/fixtures/cf08-if-loop-entry/controls/LoopRestoreGotoW.class"
        ),
        Some(0xc8),
    );
    let (effect_prefix, _, saw_effect_prefix, _) = probe(
        include_bytes!(
            "../../../../../tests/fixtures/cf08-if-loop-entry/controls/LoopRestoreEffectPrefix.class"
        ),
        None,
    );
    assert_eq!(
        original.len(),
        1,
        "the original raw class has one proved entry"
    );
    assert_eq!(wide.len(), 1, "the goto_w variant has one proved entry");
    assert_ne!(
        original[0].2, wide[0].2,
        "the loop target comes from its actual Region"
    );
    assert!(
        original_stops && wide_stops,
        "both real positive IRs exercise stops"
    );
    assert!(
        saw_effect_prefix,
        "the negative input reaches the intended two-op block"
    );
    assert!(
        effect_prefix.is_empty(),
        "an effect before goto is not transfer-only"
    );
    for ((_, bci, _), report) in original
        .iter()
        .map(|proof| (proof, &original_report))
        .chain(wide.iter().map(|proof| (proof, &wide_report)))
    {
        assert!(report.produced(), "the full fixture report is produced");
        assert!(
            report
                .source_map
                .derived_of_bci(*bci)
                .iter()
                .any(|segment| { segment.text(&report.text).trim_start().starts_with("if (") })
        );
    }
}

#[test]
fn exception_if_join_transfer_rejects_a_canonical_exception_edge() {
    use jarde_jvm::method_ir::CanonicalEdgeKind;

    let (_, _, _, _, report, _, _, _, _) = fixture_value_attempts_with_tree_observing(
        EXCEPTION_IF_JOIN_FIXTURE,
        "withException",
        "(I)I",
        None,
        None,
        |recovered, canonical, ssa, operations, _, _, _, _, _, _, _, budget| {
            eprintln!("ExceptionIfJoin recovered tree: {:#?}", recovered.regions);
            let mut matching_if = None;
            for root in &recovered.regions {
                collect_guards(root, &mut |candidate| {
                    if matches!(candidate, Region::If { branch_bci: 12, .. }) {
                        assert!(
                            matching_if.replace(candidate.clone()).is_none(),
                            "branch@12 has more than one recovered If"
                        );
                    }
                });
            }
            let Some(Region::If {
                then_arm,
                join: Some(join),
                ..
            }) = matching_if.as_ref()
            else {
                panic!(
                    "the real recovered tree has no If@12 with a join: {:#?}",
                    recovered.regions
                );
            };
            assert_eq!(join.bci(), 27, "javap pins the If join");

            let Region::Fallback {
                blocks,
                reason:
                    crate::region::FallbackReason::ExceptionEdge {
                        block_bci: 15,
                        handler_ordinal: 0,
                    },
            } = then_arm.as_ref()
            else {
                panic!("the real exceptional arm must retain its physical quote: {then_arm:#?}");
            };
            let [terminal] = blocks.as_slice() else {
                panic!("the real exceptional arm has one physical block: {blocks:?}");
            };
            let ssa_block = ssa
                .block(terminal)
                .expect("the real terminal canonical block has SSA");
            let bcis: Vec<_> = ssa_block
                .instructions()
                .iter()
                .map(SsaInstruction::bci)
                .collect();
            assert_eq!(bcis, [15, 18, 21], "javap pins the source block");
            assert!(matches!(operations.get(15), Some(Operation::Invoke(_))));
            assert!(matches!(
                operations.get(18),
                Some(Operation::Increment { .. })
            ));
            assert_eq!(operations.get(21), Some(&Operation::Transfer));

            let outgoing: Vec<_> = canonical
                .edges()
                .iter()
                .filter(|edge| edge.from() == terminal)
                .collect();
            assert_eq!(outgoing.len(), 2, "full canonical outgoing set");
            assert!(
                outgoing
                    .iter()
                    .any(|edge| { edge.kind() == CanonicalEdgeKind::Normal && edge.to() == join })
            );
            assert!(outgoing.iter().any(|edge| {
                matches!(edge.kind(), CanonicalEdgeKind::Exception { .. }) && edge.to().bci() == 36
            }));
            assert_eq!(
                    nonempty_if_join_transfer(
                        then_arm,
                        Some(join),
                        canonical,
                        ssa,
                        operations,
                        budget,
                    )
                    .expect("the bounded edge proof completes"),
                    None,
                    "the actual arm with an exception edge cannot gain an If origin"
                );
        },
    );
    eprintln!("ExceptionIfJoin recovery: {}", report.text);
    assert!(report.produced(), "{:?}", report.outcome);
    assert!(report.text.contains("// @bytecode"));
    assert!(
        !report
            .source_map
            .derived_of_bci(21)
            .iter()
            .any(|segment| { segment.text(&report.text).trim_start().starts_with("if (") })
    );
}

#[test]
fn intermediate_join_proof_binds_both_phis_and_ordered_bridge() {
    let (_, ordinary, _, recovered, _, _, tree, attempt, phi_uses) =
        fixture_value_attempts_with_tree(INTERMEDIATE_JOIN_FIXTURE, "choose", "(I)I", None, None);
    assert!(matches!(
        ordinary,
        ConditionalValueAttempt::Refused(ConditionalValueRefusal::NonStraightArm)
    ));
    assert!(tree.is_none());
    let IntermediateJoinAttempt::Proved(proof) = attempt else {
        panic!("the frozen two-join shape must prove: {attempt:?}");
    };
    assert_eq!(
        (
            proof.branch_bci,
            proof.child.branch_bci,
            proof.child.join.bci(),
            proof.join.bci()
        ),
        (1, 6, 18, 26)
    );
    assert_eq!(
        proof
            .bridge_steps
            .iter()
            .map(|step| step.bci)
            .collect::<Vec<_>>(),
        vec![18, 19, 20]
    );
    assert_eq!(proof.child.consumer_bci, 19);
    assert_eq!(proof.consumer_bci, 26);
    assert_eq!(proof.bridge_terminal.bci(), 18);
    assert_eq!(
        phi_uses.iter().find(|(join, _)| *join == 18).unwrap().1[0].bci(),
        Some(19)
    );
    assert_eq!(
        phi_uses.iter().find(|(join, _)| *join == 26).unwrap().1[0].bci(),
        Some(26)
    );
    assert!(proof.child_on_true);
    assert!(
        recovered
            .regions
            .iter()
            .filter(|region| region.blocks().iter().any(|block| block.bci() == 18))
            .count()
            == 1
    );
}

#[test]
fn one_armed_early_return_tail_is_not_an_intermediate_join_value() {
    fn empty_sibling(region: &mut Region) {
        let Region::If { else_arm, .. } = region else {
            panic!("the fixture root is an if");
        };
        **else_arm = Region::Straight { blocks: Vec::new() };
    }
    let (region, _, _, _, _, _, _, attempt, _) = fixture_value_attempts_with_tree(
        INTERMEDIATE_JOIN_FIXTURE,
        "choose",
        "(I)I",
        None,
        Some(empty_sibling),
    );
    assert!(has_early_return_tail(&region));
    assert!(matches!(attempt, IntermediateJoinAttempt::NotCandidate));
}

#[test]
fn intermediate_join_proof_rejects_a_second_owner_of_the_bridge_block() {
    fn overlap_bridge(region: &mut Region) {
        let Region::If {
            then_arm, else_arm, ..
        } = region
        else {
            panic!("the frozen outer conditional must remain an If");
        };
        let Region::Sequence { regions } = then_arm.as_ref() else {
            panic!("the frozen true arm contains the child and bridge");
        };
        let [_, Region::Straight { blocks: bridge }] = regions.as_slice() else {
            panic!("the frozen true arm has one straight bridge");
        };
        let bridge_block = bridge[0].clone();
        let Region::Straight { blocks: sibling } = else_arm.as_mut() else {
            panic!("the frozen false arm is straight");
        };
        sibling.push(bridge_block);
        assert_eq!(
            region
                .blocks()
                .iter()
                .filter(|block| block.bci() == 18)
                .count(),
            2
        );
    }

    // This is a proof-unit corruption of Region ownership, not a claim that javac produced
    // such a tree. The unmodified class supplies real canonical edges and SSA identities.
    let (_, _, _, _, _, _, _, attempt, _) = fixture_value_attempts_with_tree(
        INTERMEDIATE_JOIN_FIXTURE,
        "choose",
        "(I)I",
        None,
        Some(overlap_bridge),
    );
    assert!(matches!(attempt, IntermediateJoinAttempt::Refused(_)));
}

#[test]
fn intermediate_join_proof_rejects_a_second_ssa_use() {
    // Direct SSA proof unit: preserve the frozen class's real child and outer
    // Phi use records, then add a second consumer of the child Phi. JVM DUP
    // creates a new SSA identity, so it cannot stand in for this fact.
    let (_, _, _, _, _, _, _, attempt, phi_uses) =
        fixture_value_attempts_with_tree(INTERMEDIATE_JOIN_FIXTURE, "choose", "(I)I", None, None);
    assert!(matches!(attempt, IntermediateJoinAttempt::Proved(_)));
    let child_uses = &phi_uses.iter().find(|(join, _)| *join == 18).unwrap().1;
    let outer_uses = &phi_uses.iter().find(|(join, _)| *join == 26).unwrap().1;
    assert_eq!(
        child_uses.iter().map(SsaUse::bci).collect::<Vec<_>>(),
        [Some(19)]
    );
    assert_eq!(
        outer_uses.iter().map(SsaUse::bci).collect::<Vec<_>>(),
        [Some(26)]
    );
    assert!(exactly_one_use(child_uses).is_ok());
    let mut extra_use = child_uses.clone();
    extra_use.push(outer_uses[0].clone());
    assert_eq!(extra_use[1].bci(), Some(26));
    assert_eq!(
        exactly_one_use(&extra_use),
        Err(ConditionalValueRefusal::PhiUseCount)
    );
}

#[test]
fn intermediate_join_proof_rejects_a_verifier_valid_unknown_operation() {
    // The source graph has the same two joins and operand types, but IXOR is
    // outside the bridge's explicitly proved iadd language.
    let (_, _, _, _, report, _, _, attempt, phi_uses) = fixture_value_attempts_with_tree(
        INTERMEDIATE_UNKNOWN_OPERATION_FIXTURE,
        "choose",
        "(I)I",
        None,
        None,
    );
    assert_eq!(
        phi_uses.iter().find(|(join, _)| *join == 18).unwrap().1[0].bci(),
        Some(19)
    );
    assert!(matches!(attempt, IntermediateJoinAttempt::Refused(_)));
    assert!(report.text.contains("@bytecode"));
}

#[test]
fn the_frozen_boolean_short_circuit_return_has_a_closed_value_proof() {
    let (region, _, _, _, report, short_attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_RETURN_FIXTURE, "and", "(II)Z", None);
    assert!(
        matches!(region, Region::ShortCircuitValue { .. }),
        "candidate was not a short-circuit value region: {region:?}"
    );
    assert!(
        matches!(short_attempt, ShortCircuitValueAttempt::Proved(_)),
        "the return chain should already have a closed CFG/SSA proof: {short_attempt:?}"
    );
    assert!(
        report.text.contains("&&"),
        "the proved return was not projected: {}\n{:?}",
        report.text,
        report.fallbacks
    );
}

#[test]
fn a_conditional_proof_binds_each_straight_arm_to_one_stack_phi_and_consumer() {
    let (region, attempt, producer_bcis, _, _) =
        fixture_conditional_attempt(TERNARY_CORE_FIXTURE, "returned", "(Z)I");
    assert!(matches!(region, Region::If { .. }));
    let ConditionalValueAttempt::Proved(proof) = attempt else {
        panic!("the minimal legal conditional has a two-arm stack Phi: {attempt:?}");
    };
    assert_eq!(proof.branch_bci, 1);
    assert_eq!(proof.join.bci(), 13);
    assert_eq!(proof.stack_depth, 0);
    assert_eq!(proof.consumer_bci, 13);
    assert_ne!(proof.when_true, proof.when_false);
    assert_eq!(
        producer_bcis,
        Some((4, 10)),
        "true selects the fall-through a() arm"
    );

    for (name, descriptor) in [
        ("returned", "(Z)I"),
        ("assigned", "(Z)I"),
        ("arithmetic", "(Z)I"),
        ("callArgument", "(Z)I"),
        ("reference", "(Z)Ljava/lang/String;"),
        ("overloadChoice", "(Z)Ljava/lang/String;"),
        ("throwing", "(Z)I"),
    ] {
        let (region, attempt, _, _, _) =
            fixture_conditional_attempt(TERNARY_VALUES_FIXTURE, name, descriptor);
        assert!(matches!(region, Region::If { .. }), "{name}: {region:?}");
        assert!(
            matches!(attempt, ConditionalValueAttempt::Proved(_)),
            "{name}: {attempt:?}"
        );
    }
}

#[test]
fn a_three_leaf_nested_conditional_is_published_as_one_value() {
    let (_, attempt, report, tree_proof) =
        fixture_conditional_tree_attempt(NESTED_CONDITIONAL_FIXTURE, "nested", "(I)I");
    assert!(
        matches!(attempt, ConditionalValueAttempt::Refused(_)),
        "the old two-arm proof must remain narrow: {attempt:?}"
    );
    assert!(
        report.text.contains("?"),
        "the three-leaf value was not rendered as a conditional: {}",
        report.text
    );
    assert!(
        !report.text.contains("stack depth 0 is the entry state"),
        "the unresolved entry fallback leaked through: {}",
        report.text
    );
    assert!(
        tree_proof.is_some(),
        "the common-join tree proof is missing"
    );
}

#[test]
fn nested_conditionals_in_the_false_arm_and_four_leaf_trees_are_supported() {
    let (_, attempt, report, tree_proof) =
        fixture_conditional_tree_attempt(NESTED_TREE_FIXTURE, "falseNested", "(I)I");
    assert!(
        matches!(attempt, ConditionalValueAttempt::Refused(_)),
        "the established two-arm proof must remain unchanged: {attempt:?}"
    );
    assert!(report.text.contains("?"), "{}", report.text);
    assert!(
        !report.text.contains("stack depth 0 is the entry state"),
        "the four-leaf stack Phi was not rendered: {}",
        report.text
    );
    assert!(
        tree_proof.is_some(),
        "the deeper shared-join proof is missing"
    );
}

#[test]
fn an_unproven_common_reference_type_refuses_the_complete_tree() {
    let (_, _, report, tree_proof) = fixture_conditional_tree_attempt(
        NESTED_UNKNOWN_TYPE_FIXTURE,
        "unknown",
        "(ILNestedType$Left;LNestedType$Right;)Ljava/lang/Object;",
    );
    assert!(
        tree_proof.is_some(),
        "the CFG and SSA tree should be complete"
    );
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Fallback);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
    assert!(
        !report.text.contains("?"),
        "a conditional with an unknown reference join type was published: {}",
        report.text
    );
}

#[test]
fn an_independent_effect_before_a_nested_if_prevents_tree_folding() {
    let (_, _, report, tree_proof) =
        fixture_conditional_tree_attempt(NESTED_INDEPENDENT_EFFECT_FIXTURE, "choose", "(ZZ)I");
    assert!(
        tree_proof.is_none(),
        "the sequence with an independent call is not a tree leaf"
    );
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Fallback);
    assert!(
        report.text.contains("@bytecode 4"),
        "the independent effect at BCI 4 was lost: {}",
        report.text
    );
    assert!(
        !report.text.contains("?"),
        "the branch was partially projected after proof refusal: {}",
        report.text
    );
}

#[test]
fn a_nested_value_carried_into_a_later_argument_is_not_published_as_a_tree() {
    let (_, _, report, tree_proof) =
        fixture_conditional_tree_attempt(NESTED_REPEATED_USE_FIXTURE, "run", "(I)V");
    assert!(
        tree_proof.is_none(),
        "a stack value carried across a second argument test is outside the one-consumer proof"
    );
    assert!(report.text.contains("@bytecode"), "{}", report.text);
}

#[test]
fn nested_effect_values_are_presented_once_at_their_consumer() {
    let (_, _, _, _, report) = fixture_conditional_attempt(
        NESTED_CONDITIONAL_FIXTURE,
        "nestedEffects",
        "(ILjava/lang/StringBuilder;)I",
    );
    assert!(report.text.contains("?"), "{}", report.text);
    assert!(
        !report.text.contains("stack depth 0 is the entry state"),
        "the effectful nested value was not recovered: {}",
        report.text
    );
}

#[test]
fn an_external_edge_into_a_nested_test_keeps_the_region_quoted() {
    // Make the outer true arm enter the nested false-arm test as a second predecessor. The
    // nop preserves the empty stack expected at that test; the resulting class remains
    // analyzable but no longer has a closed conditional tree.
    let changed = replace_one_bytecode_sequence(
        NESTED_TREE_FIXTURE,
        &[0x04, 0xa7, 0x00, 0x16],
        &[0x00, 0xa7, 0x00, 0x03],
    );
    let (region, _, report, tree_proof) =
        fixture_conditional_tree_attempt(&changed, "falseNested", "(I)I");
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Fallback);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
    assert!(
        tree_proof.is_none(),
        "the closed tree proof admitted an external entry"
    );
    assert!(
        report.text.contains("?"),
        "the independently structured child after the join should remain visible; only the external-entry candidate is refused: {region:?}\n{}",
        report.text
    );
}

#[test]
fn a_switch_join_is_not_admitted_as_an_if_conditional_value() {
    let (region, attempt, _, _, _) =
        fixture_conditional_attempt(CONDITIONAL_SWITCH_FIXTURE, "choose", "(I)I");
    assert!(matches!(region, Region::Switch { .. }));
    assert_eq!(
        attempt,
        ConditionalValueAttempt::Refused(ConditionalValueRefusal::NotIf)
    );
}

#[test]
fn shared_false_short_circuit_has_one_region_owner_and_one_field_write() {
    let (region, attempt, _, recovered, report) =
        fixture_conditional_attempt(SHORT_CIRCUIT_BASE_FIXTURE, "<init>", "()V");
    let Region::ShortCircuitValue {
        tests,
        consumer_bci,
        ..
    } = region
    else {
        panic!("the bounded shared-false shape gets its own Region: {region:?}");
    };
    assert_eq!(
        (
            tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
            consumer_bci
        ),
        (vec![15, 26], 34)
    );
    assert_eq!(
        attempt,
        ConditionalValueAttempt::Refused(ConditionalValueRefusal::NotIf),
        "Region ownership does not claim an SSA value proof"
    );
    let owned: Vec<_> = recovered
        .regions
        .iter()
        .flat_map(Region::blocks)
        .cloned()
        .collect();
    let unique: BTreeSet<_> = owned.iter().cloned().collect();
    assert_eq!(
        owned.len(),
        unique.len(),
        "each physical block has one owner"
    );
    assert_eq!(
        owned.iter().map(CanonicalBlockId::bci).collect::<Vec<_>>(),
        [0, 18, 29, 33, 34]
    );
    assert!(recovered.is_structured());
    assert!(recovered.fallbacks().is_empty());
    assert!(recovered.regions.iter().all(|region| !matches!(
        region,
        Region::Fallback {
            reason: crate::region::FallbackReason::Loop { block_bci: 34 },
            ..
        }
    )));
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_eq!(
        report
            .text
            .matches("capturedVisibleBeforeBaseReturns =")
            .count(),
        1,
        "the shared value writes its field once:\n{}",
        report.text
    );
    assert!(report.regions.iter().any(|region| {
        region.blocks == [0, 18, 29, 33, 34] && region.structured && region.code.is_none()
    }));
    assert!(report.source_map.segments().iter().any(|segment| {
        [15, 26, 29, 30, 33, 34]
            .iter()
            .all(|bci| segment.origin().bcis().contains(bci))
            && segment
                .text(&report.text)
                .contains("capturedVisibleBeforeBaseReturns")
    }));
    for bci in [37, 38, 41] {
        assert!(
            report
                .source_map
                .segments()
                .iter()
                .any(|segment| { segment.origin().bcis().contains(&bci) })
        );
    }
}

#[test]
fn mixed_short_circuit_graphs_have_one_owner_and_one_proved_field_write() {
    for name in ["andOr", "orAnd"] {
        let (region, _, _, recovered, report, attempt) =
            fixture_value_attempts(MIXED_SHORT_CIRCUIT_FIXTURE, name, "(Z)V", None);
        let Region::ShortCircuitValue {
            tests,
            test_edges,
            consumer_bci,
            ..
        } = &region
        else {
            panic!("{name} must have one graph owner: {region:?}");
        };
        assert_eq!(
            tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
            [1, 7, 13]
        );
        assert_eq!(test_edges.len(), 3);
        assert_eq!(*consumer_bci, 21);
        let owned = recovered
            .regions
            .iter()
            .flat_map(Region::blocks)
            .collect::<Vec<_>>();
        assert_eq!(
            owned.len(),
            owned.iter().copied().collect::<BTreeSet<_>>().len()
        );
        let ShortCircuitValueAttempt::Proved(proof) = attempt else {
            panic!("{name} graph proof failed: {attempt:?}\n{region:?}");
        };
        assert_eq!(proof.test_bcis, [1, 7, 13]);
        assert_eq!(
            proof.consumer,
            ShortCircuitConsumer::Field(
                JvmBytes::from_unicode("MixedBooleanField"),
                JvmBytes::from_unicode("result"),
                JvmBytes::from_unicode("Z")
            )
        );
        assert_eq!(
            report.quality,
            jarde_jvm::ir::Quality::Structured,
            "{name}: {}",
            report.text
        );
        assert_eq!(report.text.matches("MixedBooleanField.result =").count(), 1);
        assert!(
            !report.text.contains("@bytecode"),
            "{name}: {}",
            report.text
        );
        let mapped = report
            .source_map
            .segments()
            .iter()
            .flat_map(|segment| segment.origin().bcis().clone())
            .collect::<BTreeSet<_>>();
        for bci in [0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 24] {
            assert!(
                mapped.contains(&bci),
                "{name}: missing BCI {bci}: {}",
                report.text
            );
        }
    }
}

#[test]
fn mixed_short_circuit_return_reuses_the_graph_and_proves_boolean_consumer() {
    let (region, _, _, recovered, report, attempt) =
        fixture_value_attempts(MIXED_SHORT_CIRCUIT_RETURN_FIXTURE, "value", "(Z)Z", None);
    let Region::ShortCircuitValue {
        tests,
        consumer_bci,
        ..
    } = &region
    else {
        panic!("the return shares the bounded graph owner: {region:?}");
    };
    assert_eq!(
        tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
        [1, 7, 13]
    );
    assert_eq!(*consumer_bci, 21);
    let owned = recovered
        .regions
        .iter()
        .flat_map(Region::blocks)
        .collect::<Vec<_>>();
    assert_eq!(
        owned.len(),
        owned.iter().copied().collect::<BTreeSet<_>>().len()
    );
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("the return consumer must prove: {attempt:?}");
    };
    assert_eq!(proof.consumer, ShortCircuitConsumer::Return);
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("return ").count(), 1, "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    for bci in [0, 1, 4, 7, 10, 13, 16, 17, 20, 21] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "unmapped {bci}: {}",
            report.text
        );
    }
}

#[test]
fn an_int_ireturn_preserves_its_literal_values() {
    let (region, _, _, _, report, attempt) = fixture_value_attempts(
        MIXED_SHORT_CIRCUIT_INT_RETURN_FIXTURE,
        "value",
        "(Z)I",
        None,
    );
    assert!(
        matches!(region, Region::ShortCircuitValue { .. }),
        "{region:?}"
    );
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Proved(_)),
        "{attempt:?}"
    );
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        report.text
    );
    assert!(report.text.contains("return "), "{}", report.text);
    assert!(report.text.contains("?"), "{}", report.text);
    for bci in [0, 1, 4, 7, 10, 13, 16, 17, 20, 21] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "unmapped {bci}: {}",
            report.text
        );
    }
}

#[test]
fn cf04_nested_int_return_has_one_closed_value_and_physical_origin() {
    let (region, _, _, _, report, attempt) =
        fixture_value_attempts(CF04_NESTED_INT_FIXTURE, "nested", "(ZZZ)I", None);
    let Region::ShortCircuitValue {
        tests,
        consumer_bci,
        ..
    } = &region
    else {
        panic!("the nested chain has no shared value region: {region:?}");
    };
    assert_eq!(
        tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
        [1, 5, 12]
    );
    assert_eq!(*consumer_bci, 20);
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("the integer return has no closed proof: {attempt:?}");
    };
    assert_eq!(proof.consumer, ShortCircuitConsumer::Return);
    assert_ne!(proof.true_producer, proof.false_producer);
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("return ").count(), 1, "{}", report.text);
    assert!(report.text.contains("? 1 : 2"), "{}", report.text);
    for bci in [1, 5, 12, 15, 16, 19, 20] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "unmapped {bci}: {}",
            report.text
        );
    }
}

#[test]
fn cf04_int_return_refuses_a_non_literal_producer() {
    let non_literal = replace_one_bytecode_sequence(
        CF04_NESTED_INT_FIXTURE,
        &[0x04, 0xa7, 0x00, 0x04, 0x05, 0xac],
        &[0x04, 0xa7, 0x00, 0x04, 0x1c, 0xac],
    );
    let (original_region, _, _, _, _, _) =
        fixture_value_attempts(CF04_NESTED_INT_FIXTURE, "nested", "(ZZZ)I", None);
    let (_, _, _, _, report, attempt) =
        fixture_value_attempts(&non_literal, "nested", "(ZZZ)I", Some(&original_region));
    assert_eq!(
        attempt,
        ShortCircuitValueAttempt::Refused(ShortCircuitValueRefusal::Producer)
    );
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Fallback,
        "{}",
        report.text
    );
    for bci in [15, 19, 20] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "unmapped {bci}: {}",
            report.text
        );
    }
}

#[test]
fn cf04_int_return_refuses_extra_consumer_and_handler_edges() {
    let (original_region, _, _, _, _, _) =
        fixture_value_attempts(CF04_NESTED_INT_FIXTURE, "nested", "(ZZZ)I", None);
    for (name, return_bci) in [("extraConsumer", 24), ("protectedReturn", 23)] {
        let (region, _, _, _, report, attempt) = fixture_value_attempts(
            CF04_NESTED_INT_NEGATIVE_FIXTURE,
            name,
            "(ZZZ)I",
            (name == "extraConsumer").then_some(&original_region),
        );
        assert!(
            !matches!(attempt, ShortCircuitValueAttempt::Proved(_)),
            "{name}: a non-unique consumer or exception edge was admitted: {region:?}"
        );
        if name == "extraConsumer" {
            assert_eq!(
                attempt,
                ShortCircuitValueAttempt::Refused(ShortCircuitValueRefusal::Consumer)
            );
        }
        assert_eq!(
            report.quality,
            jarde_jvm::ir::Quality::Fallback,
            "{name}: {}",
            report.text
        );
        assert!(
            !report.source_map.of_bci(return_bci).is_empty(),
            "{name}: {}",
            report.text
        );
    }
}

#[test]
fn mixed_short_circuit_argument_proves_one_static_boolean_sink() {
    let (region, _, _, recovered, report, attempt) =
        fixture_value_attempts(MIXED_SHORT_CIRCUIT_ARGUMENT_FIXTURE, "call", "(Z)V", None);
    let Region::ShortCircuitValue {
        tests,
        consumer_bci,
        ..
    } = &region
    else {
        panic!("the call shares the bounded graph owner: {region:?}");
    };
    assert_eq!(
        tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
        [1, 7, 13]
    );
    assert_eq!(*consumer_bci, 21);
    let owned = recovered
        .regions
        .iter()
        .flat_map(Region::blocks)
        .collect::<Vec<_>>();
    assert_eq!(
        owned.len(),
        owned.iter().copied().collect::<BTreeSet<_>>().len()
    );
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("the invocation consumer must prove: {attempt:?}");
    };
    let ShortCircuitConsumer::Invoke(target) = proof.consumer else {
        panic!("the proof must retain the decoded Methodref");
    };
    assert_eq!(
        (
            target.kind(),
            target.owner(),
            target.name(),
            target.descriptor()
        ),
        (InvokeKind::Static, "MixedBooleanArgument", "sink", "(Z)V")
    );
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("sink(").count(), 1, "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    for bci in [0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 24] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "unmapped {bci}: {}",
            report.text
        );
    }
}

#[test]
fn mixed_short_circuit_local_has_one_direct_phi_store_and_two_name_reads() {
    let (region, _, _, _, report, attempt) =
        fixture_value_attempts(MIXED_SHORT_CIRCUIT_LOCAL_FIXTURE, "one", "(Z)Z", None);
    assert!(matches!(
        region,
        Region::ShortCircuitValue {
            consumer_bci: 21,
            ..
        }
    ));
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("the local store must be the Phi's sole direct use: {attempt:?}");
    };
    assert!(matches!(proof.consumer, ShortCircuitConsumer::Local(1, _)));
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("boolean local1 =").count(), 1);
    assert!(report.text.contains("MixedBooleanLocal.result = local1;"));
    assert!(report.text.contains("return local1;"));
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    for bci in [0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 23, 26, 27] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "unmapped {bci}: {}",
            report.text
        );
    }
}

#[test]
fn instance_field_short_circuit_has_one_physical_owner_and_two_exact_operands() {
    let (region, _, _, recovered, report, attempt) =
        fixture_value_attempts(MIXED_SHORT_CIRCUIT_INSTANCE_FIXTURE, "one", "(ZZ)V", None);
    let Region::ShortCircuitValue {
        tests,
        consumer_bci,
        ..
    } = &region
    else {
        panic!("the instance field graph needs one Region owner: {region:?}");
    };
    assert_eq!(
        tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
        [5, 11, 17]
    );
    assert_eq!(*consumer_bci, 25);
    let owned = recovered
        .regions
        .iter()
        .flat_map(Region::blocks)
        .collect::<Vec<_>>();
    assert_eq!(
        owned.len(),
        owned.iter().copied().collect::<BTreeSet<_>>().len()
    );
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("the instance field operands must prove: {attempt:?}");
    };
    assert_eq!(proof.stack_depth, 1);
    assert!(matches!(
        proof.consumer,
        ShortCircuitConsumer::InstanceField(ref owner, ref name, ref descriptor, _)
            if owner.0.as_slice() == b"MixedShortCircuitField$Box" && name.0.as_slice() == b"result" && descriptor.0.as_slice() == b"Z"
    ));
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("target(arg1).result =").count(), 1);
}

#[test]
fn instance_field_near_misses_keep_one_complete_quote() {
    for (name, descriptor) in [
        ("numeric", "(ZZ)V"),
        ("duplicated", "(ZZ)Z"),
        ("compound", "(ZZ)V"),
    ] {
        let (region, _, _, _, report, attempt) = fixture_value_attempts(
            MIXED_SHORT_CIRCUIT_INSTANCE_CONTROLS_FIXTURE,
            name,
            descriptor,
            None,
        );
        assert!(
            matches!(region, Region::ShortCircuitValue { .. }),
            "{name}: {region:?}"
        );
        let expected = if name == "numeric" {
            ShortCircuitValueRefusal::Field
        } else {
            ShortCircuitValueRefusal::Consumer
        };
        assert_eq!(
            attempt,
            ShortCircuitValueAttempt::Refused(expected),
            "{name}"
        );
        assert_eq!(report.quality, jarde_jvm::ir::Quality::Fallback, "{name}");
        assert!(report.text.contains("@bytecode"), "{name}: {}", report.text);
    }
}

#[test]
fn instance_receiver_with_an_earlier_static_owner_cannot_be_emitted_twice() {
    let (region, _, _, _, report, attempt) = fixture_value_attempts(
        MIXED_SHORT_CIRCUIT_INSTANCE_CONTROLS_FIXTURE,
        "sharedReceiver",
        "(ZZ)V",
        None,
    );
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Proved(_)),
        "{attempt:?}"
    );
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Fallback,
        "{}",
        report.text
    );
    assert!(report.text.contains("@bytecode"), "{}", report.text);
}

#[test]
fn inherited_field_owner_cannot_claim_a_derived_receiver_type() {
    let (region, _, _, _, report, attempt) = fixture_value_attempts(
        MIXED_SHORT_CIRCUIT_INSTANCE_CONTROLS_FIXTURE,
        "inheritedOwner",
        "(ZZ)V",
        None,
    );
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("the graph and Phi should prove before type presentation: {attempt:?}");
    };
    assert!(matches!(
        proof.consumer,
        ShortCircuitConsumer::InstanceField(ref owner, ref name, ref descriptor, _)
            if owner.0.as_slice() == b"MixedInstanceControls$BaseBox" && name.0.as_slice() == b"result" && descriptor.0.as_slice() == b"Z"
    ));
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Fallback);
    let field = report
        .fields
        .iter()
        .find(|field| field.bci == 25)
        .expect("the actual putfield has a field-plan verdict");
    let refusal = field.refusal.as_ref().expect("the owner mismatch refuses");
    assert!(!field.presented);
    assert_eq!(field.owner, "MixedInstanceControls$BaseBox");
    assert!(refusal.message.contains("MixedInstanceControls$DerivedBox"));
    assert!(refusal.message.contains("MixedInstanceControls$BaseBox"));
    assert!(report.text.contains("@bytecode"), "{}", report.text);
    assert!(!report.text.contains(".result ="), "{}", report.text);
}

#[test]
fn extra_argument_and_instance_receiver_refuse_the_whole_graph() {
    for (name, bcis) in [
        ("many", &[0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 23, 26][..]),
        (
            "instance",
            &[0, 3, 4, 7, 10, 13, 16, 19, 20, 23, 24, 27][..],
        ),
    ] {
        let (region, _, _, _, report, attempt) = fixture_value_attempts(
            MIXED_SHORT_CIRCUIT_ARGUMENT_CONTROLS_FIXTURE,
            name,
            "(Z)V",
            None,
        );
        assert!(
            matches!(region, Region::ShortCircuitValue { .. }),
            "{name}: {region:?}"
        );
        assert!(
            matches!(attempt, ShortCircuitValueAttempt::Refused(_)),
            "{name}: {attempt:?}"
        );
        assert_eq!(
            report.quality,
            jarde_jvm::ir::Quality::Fallback,
            "{name}: {}",
            report.text
        );
        assert!(
            !report.text.contains("two(") && !report.text.contains("take("),
            "{name}: {}",
            report.text
        );
        for bci in bcis {
            assert!(
                !report.source_map.of_bci(*bci).is_empty(),
                "{name}: unmapped {bci}: {}",
                report.text
            );
        }
    }
}

#[test]
fn three_test_shared_true_chain_has_one_owner_proof_and_delayed_write() {
    let (region, _, _, recovered, report, attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_CHAIN_FIXTURE, "assign", "(ZZ)V", None);
    let Region::ShortCircuitValue {
        tests,
        consumer_bci,
        ..
    } = &region
    else {
        panic!("the entire chain must have one owner: {region:?}");
    };
    assert_eq!(
        tests.iter().map(|(_, bci)| *bci).collect::<Vec<_>>(),
        [1, 5, 11]
    );
    assert_eq!(*consumer_bci, 19);
    let owned = recovered
        .regions
        .iter()
        .flat_map(Region::blocks)
        .collect::<Vec<_>>();
    assert_eq!(
        owned.len(),
        owned.iter().copied().collect::<BTreeSet<_>>().len()
    );
    assert_eq!(
        owned.iter().map(|block| block.bci()).collect::<Vec<_>>(),
        [0, 4, 8, 14, 18, 19]
    );
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("all three tests and the one Phi must prove: {attempt:?}");
    };
    assert_eq!(proof.test_bcis, [1, 5, 11]);
    assert_eq!(proof.consumer_bci, 19);
    assert_eq!(
        proof.consumer,
        ShortCircuitConsumer::Field(
            JvmBytes::from_unicode("ChainOrField"),
            JvmBytes::from_unicode("result"),
            JvmBytes::from_unicode("Z")
        )
    );
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}\n{:?}",
        report.text,
        report.regions
    );
    assert_eq!(
        report.text.matches("ChainOrField.result =").count(),
        1,
        "{}",
        report.text
    );
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert!(report.text.contains("rhs()"), "{}", report.text);
    let mapped = report
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| segment.origin().bcis())
        .collect::<BTreeSet<_>>();
    for bci in [0, 1, 4, 5, 8, 11, 14, 15, 18, 19, 22] {
        assert!(
            mapped.contains(&bci),
            "BCI {bci} missing from source map: {}",
            report.text
        );
    }
}

#[test]
fn three_test_chain_with_non_boolean_producer_quotes_every_instruction() {
    let changed = replace_one_bytecode_sequence(
        SHORT_CIRCUIT_CHAIN_FIXTURE,
        &[0x04, 0xa7, 0x00, 0x04, 0x03, 0xb3],
        &[0x05, 0xa7, 0x00, 0x04, 0x03, 0xb3],
    );
    let (region, _, _, _, report, attempt) =
        fixture_value_attempts(&changed, "assign", "(ZZ)V", None);
    assert!(
        matches!(region, Region::ShortCircuitValue { .. }),
        "{region:?}"
    );
    assert_eq!(
        attempt,
        ShortCircuitValueAttempt::Refused(ShortCircuitValueRefusal::Producer)
    );
    assert_shared_false_refusal_is_quoted(
        &report,
        &[0, 1, 4, 5, 8, 11, 14, 15, 18, 19, 22],
        &[19],
        &["ChainOrField.result ="],
    );
    assert!(!report.text.contains("jre_region_loop"), "{}", report.text);
}

#[test]
fn frozen_shared_false_write_has_a_closed_ssa_value_proof() {
    let (region, _, _, _, report, attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_BASE_FIXTURE, "<init>", "()V", None);
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("frozen BCI 12/15, 23/26, 29/33, 34 must prove: {attempt:?}");
    };
    assert_eq!(proof.test_bcis, [15, 26]);
    assert_eq!((proof.stack_depth, proof.consumer_bci), (0, 34));
    assert_ne!(proof.true_producer, proof.false_producer);
    assert_eq!(
        proof.consumer,
        ShortCircuitConsumer::Field(
            JvmBytes::from_unicode("AnonymousSuperDispatch"),
            JvmBytes::from_unicode("capturedVisibleBeforeBaseReturns"),
            JvmBytes::from_unicode("Z")
        )
    );
    assert!(report.text.contains("capturedVisibleBeforeBaseReturns ="));
}

#[test]
fn short_circuit_write_keeps_a_local_declaration_before_the_field_effect() {
    let (region, _, _, _, report, attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_LOCAL_FIXTURE, "check", "(Z)V", None);
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    assert!(matches!(attempt, ShortCircuitValueAttempt::Proved(_)));
    let declaration = report
        .text
        .find("local1 = \"captured-value\"")
        .unwrap_or_else(|| panic!("the local is declared:\n{}", report.text));
    let assignment = report
        .text
        .find("LocalShortCircuit.visible =")
        .unwrap_or_else(|| panic!("the field is written:\n{}", report.text));
    assert!(declaration < assignment, "{}", report.text);
    assert_eq!(
        report.text.matches("LocalShortCircuit.visible =").count(),
        1
    );
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert!(report.source_map.segments().iter().any(|segment| {
        [4, 14, 17, 18, 21, 22]
            .iter()
            .all(|bci| segment.origin().bcis().contains(bci))
            && segment
                .text(&report.text)
                .contains("LocalShortCircuit.visible")
    }));
}

fn replace_one_bytecode_sequence(class: &[u8], before: &[u8], after: &[u8]) -> Vec<u8> {
    assert_eq!(before.len(), after.len());
    let matches: Vec<_> = class
        .windows(before.len())
        .enumerate()
        .filter_map(|(offset, bytes)| (bytes == before).then_some(offset))
        .collect();
    let [offset] = matches.as_slice() else {
        panic!("the frozen bytecode sequence must occur once: {before:?}, found {matches:?}");
    };
    let mut changed = class.to_vec();
    changed[*offset..*offset + before.len()].copy_from_slice(after);
    changed
}

/// A refused shared-false candidate must remain visible in the artifact from a fresh recovery
/// of the mutated class. Checking only the proof against the original Region misses ownership
/// and quality regressions in the actual report path.
fn assert_shared_false_refusal_is_quoted(
    report: &crate::report::RecoveryReport,
    required_bcis: &[u32],
    putstatic_bcis: &[u32],
    forbidden_assignments: &[&str],
) {
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Fallback,
        "{:?}\n{}",
        report.regions,
        report.text
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    for assignment in forbidden_assignments {
        assert!(
            !report.text.contains(assignment),
            "unexpected structured write `{assignment}`:\n{}",
            report.text
        );
    }

    let quoted_bcis: BTreeSet<u32> = report
        .text
        .lines()
        .filter(|line| line.trim_start().starts_with("// @bytecode "))
        .flat_map(|line| {
            line.split_whitespace()
                .skip(2)
                .take_while(|item| item.parse::<u32>().is_ok())
                .map(|bci| bci.parse().expect("quoted BCI is numeric"))
        })
        .collect();
    let mapped_bcis: BTreeSet<u32> = report
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| segment.origin().bcis().clone())
        .collect();
    for &bci in required_bcis {
        assert!(
            quoted_bcis.contains(&bci),
            "BCI {bci} is absent from the complete refusal quote:\n{}",
            report.text
        );
        assert!(
            mapped_bcis.contains(&bci),
            "BCI {bci} has no source-map origin:\n{}",
            report.text
        );
    }
    for &bci in putstatic_bcis {
        assert!(
            quoted_bcis.contains(&bci),
            "putstatic BCI {bci} must remain quoted on refusal:\n{}",
            report.text
        );
    }
}

#[test]
fn redirected_outer_edge_proves_shared_true_after_fresh_recovery() {
    // Redirecting the outer jump to the true producer creates the other valid edge polarity.
    let shared_true = replace_one_bytecode_sequence(
        SHORT_CIRCUIT_BASE_FIXTURE,
        &[0xb2, 0x00, 0x07, 0x99, 0x00, 0x12],
        &[0xb2, 0x00, 0x07, 0x99, 0x00, 0x0e],
    );
    let (mutated_region, _, _, _, report, attempt) =
        fixture_value_attempts(&shared_true, "<init>", "()V", None);
    assert!(matches!(mutated_region, Region::ShortCircuitValue { .. }));
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Proved(_)),
        "the redirected edge has a shared-true proof: {attempt:?}"
    );
    assert_eq!(
        report
            .text
            .matches("capturedVisibleBeforeBaseReturns =")
            .count(),
        1
    );
}

#[test]
fn shared_false_proof_rejects_non_boolean_producer_after_fresh_recovery() {
    // BCI 29 still supplies the Phi, but iconst_2 cannot be a boolean arm.
    let non_boolean = replace_one_bytecode_sequence(
        SHORT_CIRCUIT_BASE_FIXTURE,
        &[0x04, 0xa7, 0x00, 0x04, 0x03, 0xb3],
        &[0x05, 0xa7, 0x00, 0x04, 0x03, 0xb3],
    );
    let (mutated_region, _, _, _, report, attempt) =
        fixture_value_attempts(&non_boolean, "<init>", "()V", None);
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Refused(_)),
        "fresh recovery must refuse the mutated producer: {attempt:?}\n{mutated_region:?}"
    );
    assert_shared_false_refusal_is_quoted(
        &report,
        &[12, 15, 23, 26, 29, 30, 33, 34, 37, 38, 41],
        &[34],
        &["capturedVisibleBeforeBaseReturns ="],
    );
}

#[test]
fn shared_false_proof_rejects_independent_test_effect_after_fresh_recovery() {
    // BCI 12 now pushes 1 followed by two independent nops before the BCI 15 test.
    let extra_instruction = replace_one_bytecode_sequence(
        SHORT_CIRCUIT_BASE_FIXTURE,
        &[0xb2, 0x00, 0x07, 0x99, 0x00, 0x12],
        &[0x04, 0x00, 0x00, 0x99, 0x00, 0x12],
    );
    let (mutated_region, _, _, _, report, attempt) =
        fixture_value_attempts(&extra_instruction, "<init>", "()V", None);
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Refused(_)),
        "fresh recovery must refuse the independent test effect: {attempt:?}\n{mutated_region:?}"
    );
    assert_shared_false_refusal_is_quoted(
        &report,
        &[12, 13, 14, 15, 23, 26, 29, 30, 33, 34, 37, 38, 41],
        &[34],
        &["capturedVisibleBeforeBaseReturns ="],
    );
}

#[test]
fn shared_false_proof_rejects_second_write_after_fresh_recovery() {
    // javac's chained assignment keeps BCI 12/15, 23/26 and 29/33, then duplicates the
    // Phi at BCI 34 for two putstatic readers. No folding plan may consume this value.
    let (mutated_region, _, _, _, report, attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_DOUBLE_WRITE_FIXTURE, "<init>", "()V", None);
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Refused(_)),
        "fresh recovery must refuse the second write: {attempt:?}\n{mutated_region:?}"
    );
    assert_shared_false_refusal_is_quoted(
        &report,
        &[12, 15, 18, 20, 23, 26, 29, 30, 33, 34, 35, 38],
        &[35, 38],
        &["Probe.other =", "Probe.other2 ="],
    );
}

#[test]
fn shared_false_proof_requires_the_decoded_static_boolean_field() {
    // Change the class's sole UTF8 field descriptor Z to I. The bytecode and stack shape
    // remain valid, but the target field no longer licenses boolean assignment recovery.
    let integer_field = replace_one_bytecode_sequence(
        SHORT_CIRCUIT_BASE_FIXTURE,
        &[0x01, 0x00, 0x01, b'Z'],
        &[0x01, 0x00, 0x01, b'I'],
    );
    let (mutated_region, _, _, _, report, attempt) =
        fixture_value_attempts(&integer_field, "<init>", "()V", None);
    assert!(matches!(mutated_region, Region::ShortCircuitValue { .. }));
    assert_eq!(
        attempt,
        ShortCircuitValueAttempt::Refused(ShortCircuitValueRefusal::Field)
    );
    assert_shared_false_refusal_is_quoted(
        &report,
        &[12, 15, 23, 26, 29, 30, 33, 34, 37, 38, 41],
        &[34],
        &["capturedVisibleBeforeBaseReturns ="],
    );
}

#[test]
fn frozen_shared_true_write_proves_and_emits_one_delayed_rhs_assignment() {
    let (region, _, _, _, report, attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_SHARED_TRUE_FIXTURE, "assign", "(Z)V", None);
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    let ShortCircuitValueAttempt::Proved(proof) = attempt else {
        panic!("frozen BCI 1/7, 10/14, 15 must prove: {attempt:?}\n{region:?}");
    };
    assert_eq!(proof.test_bcis, [1, 7]);
    assert_eq!(proof.consumer_bci, 15);
    assert_eq!(
        proof.consumer,
        ShortCircuitConsumer::Field(
            JvmBytes::from_unicode("SharedTrueShortCircuit"),
            JvmBytes::from_unicode("result"),
            JvmBytes::from_unicode("Z")
        )
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Structured);
    assert_eq!(
        report
            .text
            .matches("SharedTrueShortCircuit.result =")
            .count(),
        1
    );
    assert!(
        report
            .text
            .contains("SharedTrueShortCircuit.result = arg0 || rhs();"),
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("rhs()").count(), 1, "{}", report.text);
    assert!(!report.text.contains("?"), "{}", report.text);
    assert!(!report.text.contains(": 1"), "{}", report.text);
    assert!(!report.text.contains("% 2 != 0"), "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    let mapped_bcis: BTreeSet<_> = report
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| segment.origin().bcis().clone())
        .collect();
    for bci in [0, 1, 4, 7, 10, 11, 14, 15] {
        assert!(
            mapped_bcis.contains(&bci),
            "BCI {bci} is unmapped:\n{}",
            report.text
        );
    }
}

#[test]
fn swapped_shared_true_test_edge_polarity_is_refused_as_test() {
    // Internal contract only: the frozen class bytes stay as decoded. A real conditional already
    // names its taken and fall-through successors, so flipping its opcode or retargeting the jump
    // can be another true formula. The region owns the ordered pair; exchanging one pair's fields
    // keeps that undirected successor set, and the second call still reads the frozen CFG, SSA and
    // data. It is not a JVM-negative class and not an equivalence replay.
    let (region, _, _, _, _, attempt) =
        fixture_value_attempts(SHORT_CIRCUIT_SHARED_TRUE_FIXTURE, "assign", "(Z)V", None);
    let Region::ShortCircuitValue { test_edges, .. } = &region else {
        panic!("frozen shared-true assign has no short-circuit region: {region:?}");
    };
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Proved(_)),
        "the decoded candidate must prove before its edge order is disturbed: {attempt:?}"
    );
    let undirected = |edges: &[(CanonicalBlockId, CanonicalBlockId)]| {
        edges
            .iter()
            .map(|(fallthrough, taken)| {
                let mut pair = [fallthrough.clone(), taken.clone()];
                pair.sort();
                pair
            })
            .collect::<Vec<_>>()
    };
    let before = undirected(test_edges);
    let mut swapped = region.clone();
    {
        let Region::ShortCircuitValue {
            test_edges: swapped_edges,
            ..
        } = &mut swapped
        else {
            unreachable!("the clone keeps the short-circuit region");
        };
        let (fallthrough, taken) = &mut swapped_edges[0];
        assert_ne!(
            fallthrough, taken,
            "the outer test needs two distinct successors"
        );
        std::mem::swap(fallthrough, taken);
    }
    let Region::ShortCircuitValue {
        test_edges: swapped_edges,
        ..
    } = &swapped
    else {
        unreachable!("the clone keeps the short-circuit region");
    };
    assert_eq!(before, undirected(swapped_edges));
    assert_ne!(test_edges, swapped_edges);
    let (_, _, _, _, _, swapped_attempt) = fixture_value_attempts(
        SHORT_CIRCUIT_SHARED_TRUE_FIXTURE,
        "assign",
        "(Z)V",
        Some(&swapped),
    );
    assert_eq!(
        swapped_attempt,
        ShortCircuitValueAttempt::Refused(ShortCircuitValueRefusal::Test)
    );
}

#[test]
fn shared_true_duplicate_phi_consumer_is_freshly_quoted() {
    let (region, _, _, _, report, attempt) = fixture_value_attempts(
        SHORT_CIRCUIT_SHARED_TRUE_DUPLICATE_PHI_FIXTURE,
        "assign",
        "(Z)V",
        None,
    );
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    assert!(
        matches!(attempt, ShortCircuitValueAttempt::Refused(_)),
        "fresh recovery must reject the duplicated Phi consumer: {attempt:?}\n{region:?}"
    );
    assert_shared_false_refusal_is_quoted(
        &report,
        &[1, 7, 10, 11, 14, 15, 16, 19, 22],
        &[16, 19],
        &[
            "SharedTrueDuplicatePhi.other =",
            "SharedTrueDuplicatePhi.result =",
        ],
    );
}

#[test]
fn shared_true_non_boolean_producer_is_freshly_quoted() {
    // iconst_1 at BCI 10 becomes iconst_2. The JVM frame remains the same int type, but
    // interpreting this producer as boolean true would erase its low-bit Z-store semantics.
    let (region, _, _, _, report, attempt) = fixture_value_attempts(
        SHORT_CIRCUIT_SHARED_TRUE_NON_BOOLEAN_FIXTURE,
        "assign",
        "(Z)V",
        None,
    );
    assert!(matches!(region, Region::ShortCircuitValue { .. }));
    assert_eq!(
        attempt,
        ShortCircuitValueAttempt::Refused(ShortCircuitValueRefusal::Producer),
        "fresh recovery must isolate the non-1 producer refusal: {region:?}"
    );
    assert!(!report.text.contains("&&"), "{}", report.text);
    assert!(!report.text.contains("||"), "{}", report.text);
    assert_shared_false_refusal_is_quoted(
        &report,
        &[1, 4, 7, 10, 11, 14, 15, 18],
        &[15],
        &["SharedTrueShortCircuit.result ="],
    );
}

#[test]
fn ordinary_if_and_real_loop_keep_their_region_forms() {
    let (_, _, _, conditional, _) =
        fixture_conditional_attempt(TERNARY_CORE_FIXTURE, "returned", "(Z)I");
    assert!(matches!(
        conditional.regions.first(),
        Some(Region::If { .. })
    ));
    assert!(
        conditional
            .regions
            .iter()
            .all(|region| !matches!(region, Region::ShortCircuitValue { .. }))
    );

    let (_, _, _, looping, _) = fixture_conditional_attempt(LOOP_TRANSFERS_FIXTURE, "run", "(I)I");
    assert!(
        looping
            .regions
            .iter()
            .any(|region| matches!(region, Region::Loop { .. }))
    );
    assert!(
        looping
            .regions
            .iter()
            .all(|region| !matches!(region, Region::ShortCircuitValue { .. }))
    );
}

#[test]
fn carried_constructor_argument_keeps_both_conditionals_and_all_origins() {
    let (_, _, _, _, report) = fixture_conditional_attempt(
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/constructor-conditional-delegation/ConstructorPairProbe.class"
        ),
        "<init>",
        "(Ljava/lang/String;I)V",
    );
    assert!(report.produced());
    assert!(
        report
            .text
            .contains("this(arg2 == 1 ? arg1 : \"\", arg2 == 0 ? \"\" : arg1);"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    for bci in [0, 1, 2, 3, 6, 7, 10, 12, 13, 16, 18, 21, 22, 25] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} is absent from the source map"
        );
    }
}

fn varargs_call_target(descriptor: &str) -> CallTarget {
    CallTarget::new(InvokeKind::Static, "Probe", "call", descriptor, false)
}

fn varargs_method_header(
    target: &CallTarget,
    methods: impl Iterator<Item = (&'static [u8], &'static [u8], u16)>,
) -> Option<String> {
    declared_varargs_parameter_descriptor(
        target,
        Some("Probe"),
        Some(b"java/lang/Object"),
        true,
        Some(methods),
    )
}

#[test]
fn varargs_call_binding_requires_the_unique_exact_local_declaration() {
    let target = varargs_call_target("([I)I");
    let declaration = varargs_method_header(
        &target,
        std::iter::once((b"call".as_slice(), b"([I)I".as_slice(), ACC_VARARGS)),
    );
    assert_eq!(declaration.as_deref(), Some("[I"));

    assert_eq!(
        varargs_method_header(
            &target,
            std::iter::once((b"call".as_slice(), b"([I)I".as_slice(), 0)),
        ),
        None,
        "an ordinary array parameter is not a varargs declaration"
    );
    assert_eq!(
        varargs_method_header(
            &target,
            [
                (b"call".as_slice(), b"([I)I".as_slice(), ACC_VARARGS),
                (b"call".as_slice(), b"(I)I".as_slice(), 0),
            ]
            .into_iter(),
        ),
        None,
        "a same-name overload can capture the expanded source call"
    );
    assert_eq!(
        varargs_method_header(&target, std::iter::empty()),
        None,
        "a missing or incomplete method table cannot prove the target"
    );

    let different_owner = CallTarget::new(InvokeKind::Static, "Other", "call", "([I)I", false);
    assert_eq!(
        declared_varargs_parameter_descriptor(
            &different_owner,
            Some("Probe"),
            Some(b"java/lang/Object"),
            true,
            Some(std::iter::once((
                b"call".as_slice(),
                b"([I)I".as_slice(),
                ACC_VARARGS,
            ))),
        ),
        None,
        "a name match from another owner is not a same-class target"
    );

    assert_eq!(
        declared_varargs_parameter_descriptor(
            &target,
            Some("Probe"),
            Some(b"java/lang/Number"),
            true,
            Some(std::iter::once((
                b"call".as_slice(),
                b"([I)I".as_slice(),
                ACC_VARARGS,
            ))),
        ),
        None,
        "an unknown inheritance surface is not closed"
    );
    assert_eq!(
        declared_varargs_parameter_descriptor(
            &target,
            Some("Probe"),
            Some(b"java/lang/Object"),
            false,
            Some(std::iter::once((
                b"call".as_slice(),
                b"([I)I".as_slice(),
                ACC_VARARGS,
            ))),
        ),
        None,
        "an implemented interface can contribute an overload"
    );
}

#[test]
fn one_varargs_element_is_held_when_it_can_be_the_entire_array_argument() {
    let object_array = Type::Reference("java.lang.Object[]".to_owned());
    let null = Expr::direct(ExprKind::Null, 1);
    let cast_null = Expr::new(
        ExprKind::Cast {
            ty: Type::Reference("java.lang.Object".to_owned()),
            value: Box::new(null.clone()),
            source_type_name: None,
        },
        OriginSet::new(Origin::direct(2)),
    );
    let string_array = Expr::direct(ExprKind::Local("values".to_owned()), 3)
        .presenting(Type::Reference("java.lang.String[]".to_owned()));

    assert!(single_varargs_element_may_be_fixed_array(
        &null,
        &object_array
    ));
    assert!(single_varargs_element_may_be_fixed_array(
        &cast_null,
        &object_array
    ));
    assert!(single_varargs_element_may_be_fixed_array(
        &string_array,
        &object_array
    ));
    assert!(!single_varargs_element_may_be_fixed_array(
        &Expr::direct(
            ExprKind::Str(jarde_reader::model::JvmString::from_unicode("one")),
            4
        ),
        &object_array
    ));
    assert!(!single_varargs_element_may_be_fixed_array(
        &Expr::direct(ExprKind::Integer(1), 5),
        &Type::Reference("int[]".to_owned())
    ));
}

#[derive(Clone)]
struct Cf12SwitchScopeIds {
    inner_switch_entry: CanonicalBlockId,
    other_join: CanonicalBlockId,
    join: CanonicalBlockId,
}

fn cf12_switch_scope_id(canonical: &CanonicalCfg, bci: u32) -> CanonicalBlockId {
    let matches = canonical
        .blocks()
        .iter()
        .filter(|block| block.id().bci() == bci && block.id().path().is_empty())
        .map(|block| block.id().clone())
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1, "CF12 canonical block ({bci}, [])");
    matches.into_iter().next().expect("one checked match")
}

fn cf12_switch_scope_source_block(ssa: &SsaTable, source_bci: u32) -> &CanonicalBlockId {
    let mut matches = ssa
        .blocks()
        .iter()
        .filter(|block| block.instructions().iter().any(|i| i.bci() == source_bci));
    let block = matches
        .next()
        .unwrap_or_else(|| panic!("reader SSA must identify physical source BCI {source_bci}"));
    assert!(
        matches.next().is_none(),
        "one SSA block contains source BCI"
    );
    assert!(block.block().path().is_empty());
    block.block()
}

fn cf12_switch_break_mut(region: &mut Region, source_bci: u32) -> Option<&mut Region> {
    match region {
        Region::SwitchBreak {
            source_bci: found, ..
        } if *found == source_bci => Some(region),
        Region::Sequence { regions } | Region::Loop { body: regions, .. } => regions
            .iter_mut()
            .find_map(|region| cf12_switch_break_mut(region, source_bci)),
        Region::If {
            then_arm, else_arm, ..
        } => cf12_switch_break_mut(then_arm, source_bci)
            .or_else(|| cf12_switch_break_mut(else_arm, source_bci)),
        Region::CompoundIf {
            then_arm, else_arm, ..
        } => cf12_switch_break_mut(then_arm, source_bci)
            .or_else(|| cf12_switch_break_mut(else_arm, source_bci)),
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => groups
            .iter_mut()
            .find_map(|group| cf12_switch_break_mut(&mut group.arm, source_bci)),
        Region::Guard {
            body, finally_body, ..
        } => body
            .as_deref_mut()
            .and_then(|body| cf12_switch_break_mut(body, source_bci))
            .or_else(|| {
                finally_body
                    .as_deref_mut()
                    .and_then(|body| cf12_switch_break_mut(body, source_bci))
            }),
        Region::Try { body, .. } => cf12_switch_break_mut(body, source_bci),
        Region::ShortCircuitValue { tail, .. } => tail
            .iter_mut()
            .find_map(|region| cf12_switch_break_mut(region, source_bci)),
        Region::Straight { .. }
        | Region::TwoExitReturn { .. }
        | Region::SharedTailEarlyReturn { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::Fallback { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. } => None,
    }
}

fn cf12_switch_break_in_regions(regions: &mut [Region], source_bci: u32) -> Option<&mut Region> {
    regions
        .iter_mut()
        .find_map(|region| cf12_switch_break_mut(region, source_bci))
}

fn take_cf12_switch_break(regions: &mut [Region], source_bci: u32) -> Option<Region> {
    let leaf = regions
        .iter_mut()
        .find_map(|region| cf12_switch_break_mut(region, source_bci))?;
    Some(std::mem::replace(
        leaf,
        Region::Straight { blocks: Vec::new() },
    ))
}

fn cf12_region_blocks(regions: &[Region]) -> Vec<CanonicalBlockId> {
    let mut blocks = regions
        .iter()
        .flat_map(Region::blocks)
        .cloned()
        .collect::<Vec<_>>();
    blocks.sort();
    blocks
}

#[derive(Clone)]
enum Cf12ScopeWrapper {
    InnerLoop {
        header: CanonicalBlockId,
    },
    InnerSwitch {
        branch: CanonicalBlockId,
        branch_bci: u32,
        join: CanonicalBlockId,
    },
}

impl Cf12ScopeWrapper {
    fn header(&self) -> &CanonicalBlockId {
        match self {
            Self::InnerLoop { header } => header,
            Self::InnerSwitch { branch, .. } => branch,
        }
    }
}

fn wrap_cf12_switch_break(
    regions: &mut Vec<Region>,
    source_bci: u32,
    wrapper: &Cf12ScopeWrapper,
) -> bool {
    for index in 0..regions.len() {
        let adjacent = index + 1 < regions.len()
            && matches!(
                &regions[index],
                Region::Straight { blocks }
                    if blocks.len() == 1 && &blocks[0] == wrapper.header()
            )
            && matches!(
                &regions[index + 1],
                Region::SwitchBreak { source_bci: found, .. } if *found == source_bci
            );
        if adjacent {
            let leaf = regions.remove(index + 1);
            regions[index] = match wrapper {
                Cf12ScopeWrapper::InnerLoop { header } => Region::Loop {
                    header: header.clone(),
                    tests: Vec::new(),
                    test_operator: None,
                    form: crate::region::LoopForm::Endless,
                    for_header: None,
                    body: vec![
                        Region::Straight {
                            blocks: vec![header.clone()],
                        },
                        leaf,
                    ],
                    exit: None,
                    gateway_origins: Vec::new(),
                },
                Cf12ScopeWrapper::InnerSwitch {
                    branch,
                    branch_bci,
                    join,
                } => Region::Switch {
                    prefix: Vec::new(),
                    branch: branch.clone(),
                    branch_bci: *branch_bci,
                    groups: vec![crate::region::SwitchGroup {
                        keys: Vec::new(),
                        default: true,
                        fall_through: false,
                        arm: Box::new(leaf),
                    }],
                    join: Some(join.clone()),
                },
            };
            return true;
        }
        if wrap_cf12_switch_break_region(&mut regions[index], source_bci, wrapper) {
            return true;
        }
    }
    false
}

fn wrap_cf12_switch_break_region(
    region: &mut Region,
    source_bci: u32,
    wrapper: &Cf12ScopeWrapper,
) -> bool {
    match region {
        Region::Sequence { regions } | Region::Loop { body: regions, .. } => {
            wrap_cf12_switch_break(regions, source_bci, wrapper)
        }
        Region::If {
            then_arm, else_arm, ..
        } => {
            wrap_cf12_switch_break_region(then_arm, source_bci, wrapper)
                || wrap_cf12_switch_break_region(else_arm, source_bci, wrapper)
        }
        Region::CompoundIf {
            then_arm, else_arm, ..
        } => {
            wrap_cf12_switch_break_region(then_arm, source_bci, wrapper)
                || wrap_cf12_switch_break_region(else_arm, source_bci, wrapper)
        }
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => groups
            .iter_mut()
            .any(|group| wrap_cf12_switch_break_region(&mut group.arm, source_bci, wrapper)),
        Region::Guard {
            body, finally_body, ..
        } => {
            body.as_deref_mut()
                .is_some_and(|body| wrap_cf12_switch_break_region(body, source_bci, wrapper))
                || finally_body
                    .as_deref_mut()
                    .is_some_and(|body| wrap_cf12_switch_break_region(body, source_bci, wrapper))
        }
        Region::Try { body, .. } => wrap_cf12_switch_break_region(body, source_bci, wrapper),
        Region::ShortCircuitValue { tail, .. } => wrap_cf12_switch_break(tail, source_bci, wrapper),
        Region::Straight { .. }
        | Region::TwoExitReturn { .. }
        | Region::SharedTailEarlyReturn { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::Fallback { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. } => false,
    }
}

/// Reads the frozen full CF12 class, recovers its complete Region tree with the production
/// normal-flow/concat/site path, applies a caller-supplied leaf mutation, then calls private `build`.
/// All identities, SSA, decode facts and plans come from this one reader analysis. Metamorphic
/// wrappers preserve the Region block multiset and test consumer refusal only; they are not evidence
/// for physical CFG admission.
fn build_cf12_switch_scope(
    source_bci: u32,
    mutate_regions: impl FnOnce(&mut Vec<Region>, &Cf12SwitchScopeIds, u32),
) -> (Program, Cf12SwitchScopeIds) {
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

    const CLASS: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-11/cf12-upstream-java-root-v1/harness-v3-java/capture/TestSwitchWithFallThroughCase.test/input/TestSwitchWithFallThroughCase$TestCls.class"
    );
    assert_eq!(CLASS.len(), 1563);
    assert_eq!(
        blake3::hash(CLASS).to_hex().to_string(),
        "92a103230cd6cbb8ccc535ca33a838ad3c91265b1b784d5ad5a69db824b17edd"
    );

    // Reuse the existing private test budget helper; do not create a parallel test framework.
    let mut budget = child_array_test_budget();
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(CLASS.to_vec()), &mut budget)
        .expect("the frozen complete CF12 class opens");
    let definition = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(CLASS).to_hex().to_string()),
            length: u64::try_from(CLASS.len()).expect("fixture length fits u64"),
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
    let method = PhysicalMethodId {
        owner: definition,
        name: JvmBytes(b"test".to_vec()),
        descriptor: JvmBytes(b"(IZZ)Ljava/lang/String;".to_vec()),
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
            method,
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the public reader completes the exact method analysis");
    let ir = analysis.ir();
    let declaration = ir.declaration().expect("reader states method declaration");
    let canonical = ir.canonical().expect("reader publishes canonical CFG");
    let ssa = ir.ssa().expect("reader publishes SSA");
    let code = ir.code().expect("reader publishes decoded instructions");
    assert_eq!(declaration.name().0.as_slice(), b"test");
    assert_eq!(
        declaration.descriptor().0.as_slice(),
        b"(IZZ)Ljava/lang/String;"
    );

    let operations = Operations::of(code, ir.constant_pool());
    assert!(operations.get(7).and_then(Operation::switch).is_some());
    let inner_switch_entry = cf12_switch_scope_id(canonical, 67);
    let other_join = cf12_switch_scope_id(canonical, 32);
    let join = cf12_switch_scope_id(canonical, 171);
    let ids = Cf12SwitchScopeIds {
        inner_switch_entry,
        other_join,
        join,
    };

    // Pin each recovered leaf to a real transfer instruction whose canonical Normal edge reaches
    // the same real join. This checks the fixture identity, not a new proof of Region admission.
    for source_bci in [89, 114] {
        assert_eq!(operations.get(source_bci), Some(&Operation::Transfer));
        let source = cf12_switch_scope_source_block(ssa, source_bci);
        assert!(canonical.edges().iter().any(|edge| {
            edge.from() == source
                && edge.to() == &ids.join
                && edge.kind() == jarde_jvm::method_ir::CanonicalEdgeKind::Normal
        }));
    }

    let descriptor = String::from_utf8_lossy(&declaration.descriptor().0).into_owned();
    let method_facts = crate::facts::MethodFacts::new(
        String::from_utf8_lossy(&declaration.name().0).into_owned(),
        descriptor.clone(),
        declaration.parameter_slots(),
    )
    .with_access_flags(declaration.access_flags());
    let parameter_types = method_facts.parameter_types();
    let parameter_count = method_facts.parameters();
    let has_receiver = method_facts.has_receiver();
    let return_type = return_type(&descriptor);
    let declaring_class = String::from_utf8_lossy(&declaration.class_name().0).into_owned();
    let fields = crate::field::Plan::empty();
    let field_copies = FieldCopies::prove(
        ssa,
        canonical,
        &operations,
        &fields,
        has_receiver,
        &mut budget,
    )
    .expect("the reader-backed field-copy plan completes");
    let chains = crate::concat::plan_conditional_cut_chains(
        ssa,
        canonical,
        &operations,
        &field_copies,
        &mut budget,
    )
    .expect("the reader-backed concat plan completes");
    let array_context = crate::init::ArrayCompositionContext {
        chains: &chains,
        reserved: chains.owned(),
        member_targets: &[],
        method: &method_facts,
        code,
    };
    let mut array_initializers = ArrayInitializers::prove_with_composition(
        ssa,
        &operations,
        &fields,
        Some(&array_context),
        &mut budget,
    )
    .expect("the reader-backed array plan completes");
    let sites = crate::init::sites_after_array_composition(
        crate::init::SitesContext {
            ssa,
            operations: &operations,
            chains: &chains,
            reserved: chains.owned(),
            fields: &fields,
            member_targets: &[],
            method: &method_facts,
            code,
        },
        &mut array_initializers,
        &mut budget,
    )
    .expect("the reader-backed constructor-site plan completes");
    let normal = crate::normal_flow::NormalFlowView::build(canonical, &mut budget)
        .expect("the reader-backed normal-flow view builds");
    let mut recovered = crate::region::recover(
        crate::region::RegionRecoveryInput {
            canonical,
            view: &normal,
            ssa,
            operations: &operations,
            pool: ir.constant_pool(),
            chains: &chains,
            sites: &sites,
            code,
            method_synchronized: Some(declaration.access_flags() & 0x0020 != 0),
            return_is_boolean: matches!(return_type.as_ref(), Some(crate::ast::Type::Boolean)),
            profile: &crate::pass::JAVA_8,
            guarded_type_switch: None,
        },
        &mut budget,
    )
    .expect("the full reader-backed Region tree recovers");
    crate::region::project_string_switches(&mut recovered, ir, &mut budget)
        .expect("any reader-backed string switch projection completes");
    let mut regions = recovered.regions;
    assert!(
        cf12_switch_break_in_regions(&mut regions, source_bci).is_some(),
        "the full recovered tree contains the reader leaf",
    );
    let recovered_blocks = cf12_region_blocks(&regions);
    let resources = resource_slots(&regions);
    let reuse = crate::reuse::plan(
        ssa,
        canonical,
        &operations,
        &regions,
        crate::reuse::ReuseSlotInputs {
            slots: code.max_locals,
            parameters: parameter_count,
            debug: &[],
            resources: &resources,
        },
        &mut budget,
    )
    .expect("the reader-backed local-reuse plan completes");
    let names = if has_receiver {
        crate::names::NameTable::build_with_receiver(
            parameter_count,
            code.max_locals,
            reuse.evidence(),
        )
    } else {
        crate::names::NameTable::build(parameter_count, code.max_locals, reuse.evidence())
    };
    mutate_regions(&mut regions, &ids, source_bci);
    assert_eq!(
        cf12_region_blocks(&regions),
        recovered_blocks,
        "metamorphic leaf changes preserve the full Region block multiset",
    );
    let members = None;
    let member_inner_targets = [];
    let interface_super_calls = [];
    let reference_overload_calls = [];
    let reference_relations = [];
    let captured_outer_reads = [];
    let outer_super_calls = [];

    let prologues = crate::init::Prologues::none();
    let enums = crate::enumswitch::Plan::empty();

    let program = build(
        canonical,
        ssa,
        &operations,
        Inputs {
            code,
            pool: ir.constant_pool(),
            bootstrap: ir.bootstrap_methods(),
            profile: crate::pass::JAVA_8,
            type_switch: None,
            runtime_release: 8,
            parameters: parameter_count,
            has_receiver,
            parameter_types: &parameter_types,
            return_type,
            method_access_flags: Some(declaration.access_flags()),
            debug_locals: &[],
            names: &names,
            reuse: &reuse,
            chains: &chains,
            field_copies: &field_copies,
            members,
            member_inner_targets: &member_inner_targets,
            typed_functional_target: None,
            interface_super_calls: &interface_super_calls,
            reference_overload_calls: &reference_overload_calls,
            reference_relations: &reference_relations,
            declared_types: None,
            captured_outer_reads: &captured_outer_reads,
            outer_super_calls: &outer_super_calls,
            direct_super_init_calls: &[],
            source_names: crate::names::SourceClassNames::default(),
            pool_spelled_members: false,
            physical_method: Some(declaration.identity()),
            declaring_class: Some(&declaring_class),
            direct_super_class: ir.direct_super_class(),
            direct_interfaces: ir.direct_interfaces(),
            class_methods: ir.class_methods(),
            class_fields: ir.class_fields(),
            class_attributes: ir.class_attributes(),
            bridge: None,
            sites: &sites,
            prologues: &prologues,
            fields: &fields,
            array_initializers: &array_initializers,
            enums: &enums,
            allow_array_constructor_method_references: false,
        },
        &regions,
        &mut budget,
    )
    .expect("the Builder runs to completion for a scope-consumer fixture");
    (program, ids)
}

#[derive(Clone, Copy)]
enum Cf12OutputKind {
    Break,
    Fallback,
}

fn find_cf12_output(statements: &[Stmt], source_bci: u32, wanted: Cf12OutputKind) -> Option<&Stmt> {
    for statement in statements {
        let matches = match (&statement.kind, wanted) {
            (StmtKind::Break { label: None }, Cf12OutputKind::Break) => {
                statement.origin.primary().bci() == source_bci
            }
            (StmtKind::Fallback { bcis, .. }, Cf12OutputKind::Fallback) => {
                bcis.contains(&source_bci)
            }
            _ => false,
        };
        if matches {
            return Some(statement);
        }
        let nested = match &statement.kind {
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => find_cf12_output(then_body, source_bci, wanted)
                .or_else(|| find_cf12_output(else_body, source_bci, wanted)),
            StmtKind::While { body, .. }
            | StmtKind::ForEach { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::Synchronized { body, .. } => find_cf12_output(body, source_bci, wanted),
            StmtKind::For { body, .. } => find_cf12_output(body, source_bci, wanted),
            StmtKind::Switch { arms, .. } => arms
                .iter()
                .find_map(|arm| find_cf12_output(&arm.body, source_bci, wanted)),
            StmtKind::Try {
                catches,
                body,
                finally_body,
                ..
            } => find_cf12_output(body, source_bci, wanted)
                .or_else(|| {
                    catches
                        .iter()
                        .find_map(|clause| find_cf12_output(&clause.body, source_bci, wanted))
                })
                .or_else(|| {
                    finally_body
                        .as_deref()
                        .and_then(|body| find_cf12_output(body, source_bci, wanted))
                }),
            _ => None,
        };
        if nested.is_some() {
            return nested;
        }
    }
    None
}

#[track_caller]
fn assert_cf12_fallback(program: &Program, source_bci: u32, expected_reason: &str) {
    let Some(statement) = find_cf12_output(&program.stmts, source_bci, Cf12OutputKind::Fallback)
    else {
        panic!("expected fallback at {source_bci}: {:#?}", program.stmts);
    };
    let StmtKind::Fallback { reason, bcis } = &statement.kind else {
        unreachable!()
    };
    assert!(bcis.contains(&source_bci));
    assert!(reason.contains(expected_reason), "{reason}");
    assert_eq!(statement.origin.primary().bci(), source_bci);
}

#[test]
fn cf12_switch_break_builder_consumes_only_the_reader_leaf_it_proves() {
    // Use the recovered full method tree. The exact SwitchBreak leaf has no physical blocks, so
    // changing its stated target or moving that zero-block control leaf cannot omit or duplicate a
    // local-access owner. Assert only the output at this leaf; unrelated regions may conservatively
    // fall back for their own independent reasons.
    for source_bci in [89, 114] {
        let (program, _) = build_cf12_switch_scope(source_bci, |regions, _, _| {
            assert!(cf12_switch_break_in_regions(regions, source_bci).is_some());
        });
        let statement = find_cf12_output(&program.stmts, source_bci, Cf12OutputKind::Break)
            .unwrap_or_else(|| {
                panic!(
                    "expected the exact Break at {source_bci}: {:#?}",
                    program.stmts
                )
            });
        assert!(matches!(statement.kind, StmtKind::Break { label: None }));
        assert_eq!(statement.origin.primary().bci(), source_bci);
        assert!(find_cf12_output(&program.stmts, source_bci, Cf12OutputKind::Fallback).is_none());
    }

    // Move the existing zero-block leaf to the method's end. All recovered physical regions remain
    // intact and the leaf now runs after its switch scope has popped, exercising no-active fallback.
    let (no_active, _) = build_cf12_switch_scope(89, |regions, _, source| {
        let leaf = take_cf12_switch_break(regions, source).expect("reader recovered source leaf");
        regions.push(leaf);
    });
    assert_cf12_fallback(&no_active, 89, "no active switch");

    // Mutating only the leaf's identity preserves every recovered physical owner and makes the
    // existing nearest-switch guard refuse the reader-backed source transfer.
    let (wrong_branch, _) = build_cf12_switch_scope(89, |regions, _, source| {
        let leaf =
            cf12_switch_break_in_regions(regions, source).expect("reader recovered source leaf");
        let Region::SwitchBreak { switch_bci, .. } = leaf else {
            unreachable!()
        };
        *switch_bci = 0;
    });
    assert_cf12_fallback(&wrong_branch, 89, "nearest active switch");

    let (wrong_join, ids) = build_cf12_switch_scope(89, |regions, ids, source| {
        let leaf =
            cf12_switch_break_in_regions(regions, source).expect("reader recovered source leaf");
        let Region::SwitchBreak { join, .. } = leaf else {
            unreachable!()
        };
        *join = ids.other_join.clone();
    });
    assert_ne!(ids.other_join, ids.join);
    assert_cf12_fallback(&wrong_join, 89, "nearest active switch");

    // Replace the actual adjacent Straight((67, [])) + SwitchBreak(89) with an endless Loop whose
    // header is that same real block. The body retains Straight owner 67 (Endless headers are
    // body-owned) and the zero-block leaf, so the full Region block multiset is unchanged. This synthetic tree tests
    // only the Builder's loop-depth refusal, not physical loop admission.
    let (inner_loop, _) = build_cf12_switch_scope(89, |regions, ids, source| {
        assert!(wrap_cf12_switch_break(
            regions,
            source,
            &Cf12ScopeWrapper::InnerLoop {
                header: ids.inner_switch_entry.clone(),
            },
        ));
    });
    assert_cf12_fallback(&inner_loop, 89, "nearest active switch");

    // Move the same real owner 67 into a child switch. The selector instruction at BCI 7 and child
    // join (32, []) are reader facts; the parent leaf retains (7,171), so the nearest-target guard
    // refuses it. The exact block multiset assertion proves no physical owner was duplicated.
    let (inner_switch, ids) = build_cf12_switch_scope(89, |regions, ids, source| {
        assert!(wrap_cf12_switch_break(
            regions,
            source,
            &Cf12ScopeWrapper::InnerSwitch {
                branch: ids.inner_switch_entry.clone(),
                branch_bci: 7,
                join: ids.other_join.clone(),
            },
        ));
    });
    assert_ne!(ids.other_join, ids.join);
    assert_cf12_fallback(&inner_switch, 89, "nearest active switch");
}
const REFERENCE_LOAD_NEGATIVES: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/p3-loop-body-catch-negative-load/LoadNegatives.class"
);

const REFERENCE_LOAD_CAUGHT_ALIAS: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/preserve-local-scope-refusals/v8/ScopeRefusalsEscape.class"
);

#[test]
fn reference_load_rejects_caught_parameter_alias_from_real_handler_ssa() {
    let context = iterator_test_context(
        REFERENCE_LOAD_CAUGHT_ALIAS,
        "sharedHandler",
        "(Ljava/lang/Runnable;)Ljava/lang/Object;",
        8,
    );
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("handler fixture SSA");
    let code = ir.code().expect("handler fixture code");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let (value, block, producer, store) = ssa
        .values_with_ids()
        .find_map(|(value, named)| {
            let Definition::Instruction { block, bci } = named.def() else {
                return None;
            };
            if !matches!(operations.get(*bci), Some(Operation::Load { .. }))
                || named.uses().len() != 1
                || !matches!(
                    operations.get(named.uses()[0].bci()?),
                    Some(Operation::Store { slot: 1 })
                )
            {
                return None;
            }
            let path = paths.paths.get(block)?;
            paths
                .tries
                .iter()
                .any(|try_path| path.starts_with(try_path) && path.get(try_path.len()) == Some(&1))
                .then_some((value, block.clone(), *bci, named.uses()[0].bci()?))
        })
        .expect("handler copies its catch parameter through a local Load");
    assert!(matches!(
        operations.get(producer),
        Some(Operation::Load { .. })
    ));
    assert!(matches!(
        operations.get(store),
        Some(Operation::Store { slot: 1 })
    ));
    let runnable = Decided::Type(Type::Reference("java.lang.Runnable".to_owned()));
    assert!(
        !presented_reference_load_matches_declared_type(value, ssa, Some(&runnable)),
        "the verifier-stated catch type cannot initialize the Runnable declaration"
    );
    let unqualified_object = Decided::Type(Type::Reference("Object".to_owned()));
    assert!(
        !presented_reference_load_matches_declared_type(value, ssa, Some(&unqualified_object)),
        "an unqualified Object may name a user class rather than java.lang.Object"
    );
    let java_object = Decided::Type(Type::Reference("java.lang.Object".to_owned()));
    assert!(presented_reference_load_matches_declared_type(
        value,
        ssa,
        Some(&java_object)
    ));
    let mut budget = child_array_test_budget();
    assert!(
        !presented_reference_store_value(
            ssa,
            &operations,
            &crate::init::Sites::empty(),
            &paths,
            value,
            &block,
            store,
            &mut budget,
        )
        .expect("caught-alias refusal completes")
    );
}

#[test]
fn reference_load_does_not_borrow_stack_duplicate_values() {
    let context = iterator_test_context(
        REFERENCE_LOAD_NEGATIVES,
        "multi",
        "(Ljava/lang/Object;)Ljava/lang/Object;",
        8,
    );
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("stack duplication fixture SSA");
    let code = ir.code().expect("stack duplication fixture code");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let (_, loaded) = ssa
        .values_with_ids()
        .find(|(_, value)| {
            matches!(value.def(), Definition::Instruction { bci: 0, .. })
                && matches!(value.ty(), Value::Ref(_))
        })
        .expect("aload_0 produces the fixture reference value");
    assert_eq!(loaded.uses().len(), 1, "dup reads the actual Load value");
    assert_eq!(loaded.uses()[0].bci(), Some(1));
    assert!(matches!(operations.get(1), Some(Operation::Duplicate)));
    let (stored_id, stored) = ssa
        .values_with_ids()
        .find(|(_, value)| {
            matches!(value.def(), Definition::Instruction { bci: 1, .. })
                && value.uses().iter().any(|usage| usage.bci() == Some(2))
        })
        .expect("dup defines the reference consumed by astore_1");
    assert!(
        ssa.values_with_ids().any(|(_, value)| {
            matches!(value.def(), Definition::Instruction { bci: 1, .. })
                && value.uses().iter().any(|usage| usage.bci() == Some(3))
        }),
        "the other dup output is consumed by areturn"
    );
    let block = match stored.def() {
        Definition::Instruction { block, .. } => block,
        _ => unreachable!(),
    };
    let mut budget = child_array_test_budget();
    assert!(
        !presented_reference_store_value(
            ssa,
            &operations,
            &crate::init::Sites::empty(),
            &paths,
            stored_id,
            block,
            2,
            &mut budget,
        )
        .expect("a duplicate value does not borrow the Load certificate")
    );
}

#[test]
fn reference_load_rejects_actual_store_after_intervening_effect() {
    let context = iterator_test_context(
        REFERENCE_LOAD_NEGATIVES,
        "crossEffect",
        "(Ljava/lang/Object;)Ljava/lang/Object;",
        8,
    );
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("effect fixture SSA");
    let code = ir.code().expect("effect fixture code");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let (value_id, value) = ssa
        .values_with_ids()
        .find(|(_, value)| {
            matches!(value.def(), Definition::Instruction { bci: 0, .. })
                && matches!(value.ty(), Value::Ref(_))
                && matches!(operations.get(0), Some(Operation::Load { .. }))
        })
        .expect("aload_0 produces the fixture reference value");
    assert_eq!(value.uses().len(), 1);
    assert_eq!(value.uses()[0].bci(), Some(4));
    assert!(
        matches!(operations.get(1), Some(Operation::Invoke(_))),
        "invokestatic effect()V is between reference Load@0 and Store@4"
    );
    assert!(matches!(operations.get(4), Some(Operation::Store { .. })));
    let block = match value.def() {
        Definition::Instruction { block, .. } => block,
        _ => unreachable!(),
    };
    let mut budget = child_array_test_budget();
    assert!(
        !presented_reference_store_value(
            ssa,
            &operations,
            &crate::init::Sites::empty(),
            &paths,
            value_id,
            block,
            4,
            &mut budget,
        )
        .expect("effect-separated reference store is refused")
    );
}

#[test]
fn proved_loop_assignment_consumes_real_char_and_only_known_widenings() {
    let descriptor = "(C)Z";
    let (_, _, _, _, _, _, _, _, _) = fixture_value_attempts_with_tree_observing(
        PROVED_ASSIGNMENT_CONDITION_FIXTURE,
        "test",
        descriptor,
        None,
        None,
        |recovered,
         canonical,
         ssa,
         operations,
         code,
         pool,
         bootstrap,
         direct_super_class,
         direct_interfaces,
         class_methods,
         chains,
         _| {
            let method =
                crate::facts::MethodFacts::new("test", descriptor, 2).with_access_flags(0x0001);
            let parameter_types = method.parameter_types();
            let fields = field::Plan::empty();
            let field_copies = FieldCopies::default();
            let array_context = crate::init::ArrayCompositionContext {
                chains,
                reserved: chains.owned(),
                member_targets: &[],
                method: &method,
                code,
            };
            let mut setup = compound_test_budget(1 << 25);
            let mut arrays = ArrayInitializers::prove_with_composition(
                ssa,
                operations,
                &fields,
                Some(&array_context),
                &mut setup,
            )
            .expect("fixture array plan completes");
            let sites = crate::init::sites_after_array_composition(
                crate::init::SitesContext {
                    ssa,
                    operations,
                    chains,
                    reserved: chains.owned(),
                    fields: &fields,
                    member_targets: &[],
                    method: &method,
                    code,
                },
                &mut arrays,
                &mut setup,
            )
            .expect("fixture construction sites complete");
            let resources = resource_slots(&recovered.regions);
            let reuse = crate::reuse::plan(
                ssa,
                canonical,
                operations,
                &recovered.regions,
                crate::reuse::ReuseSlotInputs {
                    slots: code.max_locals,
                    parameters: 2,
                    debug: &[],
                    resources: &resources,
                },
                &mut setup,
            )
            .expect("fixture reuse plan completes");
            let names = NameTable::build(2, code.max_locals, reuse.evidence());
            let prologues = crate::init::Prologues::none();
            let enums = crate::enumswitch::Plan::empty();
            let mut budget = compound_test_budget(1 << 25);
            let mut builder = compound_test_builder(
                canonical,
                ssa,
                code,
                operations,
                pool,
                bootstrap,
                direct_super_class,
                direct_interfaces,
                class_methods,
                chains,
                &recovered.regions,
                &names,
                &reuse,
                &parameter_types,
                &sites,
                &fields,
                &arrays,
                &field_copies,
                &prologues,
                &enums,
                2,
                Some(Type::Boolean),
                Some("jadx/tests/integration/loops/TestLoopConditionInvoke$TestCls"),
                &mut setup,
                &mut budget,
            );
            builder.has_receiver = true;

            let assignment = builder
                .local_assignments
                .get(&9)
                .cloned()
                .expect("frozen class proves the dup@9 loop assignment");
            assert_eq!(assignment.shape.store, 10);
            assert_eq!(assignment.shape.test, 11);
            assert_eq!(assignment.ty, Type::Int);
            let source_value = assignment.shape.source;
            let source = builder
                .render_value(source_value, assignment.shape.test, 1)
                .unwrap_or_else(|failure| match failure {
                    ValueRenderFailure::Refusal(reason) => {
                        panic!(
                            "the real source call was refused by Builder::render_value: {reason}"
                        )
                    }
                    ValueRenderFailure::Stop(stop) => {
                        panic!("Builder::render_value stopped for the real source call: {stop:?}")
                    }
                });
            assert_eq!(source.presented, Some(Type::Char));
            assert!(
                matches!(&source.kind, ExprKind::Call { .. }),
                "{:?}",
                source.kind
            );

            // This is the actual frozen class and actual render_value path: next() presents
            // char, while the proved local's declaration is int.
            let rendered = builder
                .duplicate_expression(
                    assignment.shape.duplicate,
                    assignment.shape.tested,
                    assignment.shape.test,
                    0,
                )
                .unwrap_or_else(|failure| match failure {
                    ValueRenderFailure::Refusal(reason) => {
                        panic!("char widening was refused at the proven assignment site: {reason}")
                    }
                    ValueRenderFailure::Stop(stop) => {
                        panic!(
                            "duplicate_expression stopped at the proven assignment site: {stop:?}"
                        )
                    }
                });
            let ExprKind::LocalAssign { ty, value, .. } = &rendered.kind else {
                panic!("the original expression presentation remains an assignment: {rendered:?}");
            };
            assert_eq!(*ty, Type::Int);
            assert_eq!(value.presented, Some(Type::Char));
            assert!(matches!(&value.kind, ExprKind::Call { .. }));
            assert_eq!(
                value.origin, source.origin,
                "the source call stays anchored once"
            );
            assert_eq!(
                rendered.origin,
                OriginSet::new(Origin::direct(assignment.shape.store))
                    .plus_derived(Origin::derived(assignment.shape.duplicate)),
                "the target store stays primary and the copy stays derived"
            );

            // These are consumer facts injected after the real call has been rendered, through
            // the existing Builder cache seam. They test the existing Java widening relation;
            // they do not claim extra valid bytecode fixtures or derive type from I-stack shape.
            for presented in [Type::Byte, Type::Short, Type::Char, Type::Int] {
                let mut observed = source.clone();
                observed.presented = Some(presented.clone());
                builder.conditional_values.insert(source_value, observed);
                let accepted = builder
                    .duplicate_expression(
                        assignment.shape.duplicate,
                        assignment.shape.tested,
                        assignment.shape.test,
                        0,
                    )
                    .unwrap_or_else(|failure| match failure {
                        ValueRenderFailure::Refusal(reason) => {
                            panic!("{presented:?} → int was refused: {reason}");
                        }
                        ValueRenderFailure::Stop(stop) => {
                            panic!("{presented:?} → int stopped: {stop:?}");
                        }
                    });
                let ExprKind::LocalAssign { ty, value, .. } = accepted.kind else {
                    panic!("consumer must retain LocalAssign for {presented:?}");
                };
                assert_eq!(ty, Type::Int);
                assert_eq!(value.presented, Some(presented));
                assert!(matches!(value.kind, ExprKind::Call { .. }));
            }

            for (presented, target) in [
                (None, Type::Int),
                (Some(Type::Boolean), Type::Int),
                (
                    Some(Type::Reference("java.lang.String".to_owned())),
                    Type::Int,
                ),
                (Some(Type::Char), Type::Byte),
                (
                    Some(Type::Char),
                    Type::Reference("java.lang.String".to_owned()),
                ),
            ] {
                let mut observed = source.clone();
                observed.presented = presented;
                builder.conditional_values.insert(source_value, observed);
                builder.local_assignments.get_mut(&9).unwrap().ty = target;
                let failure = builder
                    .duplicate_expression(
                        assignment.shape.duplicate,
                        assignment.shape.tested,
                        assignment.shape.test,
                        0,
                    )
                    .expect_err("unknown, incompatible and narrowing cases remain refused");
                let reason = match failure {
                    ValueRenderFailure::Refusal(reason) => reason,
                    ValueRenderFailure::Stop(stop) => {
                        panic!("type mismatch became a Stop: {stop:?}");
                    }
                };
                assert!(reason.contains("no matching declared type"), "{reason}");
                builder.local_assignments.get_mut(&9).unwrap().ty = Type::Int;
            }

            builder
                .conditional_values
                .insert(source_value, source.clone());
            let wrong_test = builder
                .duplicate_expression(
                    assignment.shape.duplicate,
                    assignment.shape.tested,
                    assignment.shape.test + 1,
                    0,
                )
                .expect_err("the test BCI is part of the existing proof");
            assert!(matches!(wrong_test, ValueRenderFailure::Refusal(_)));
            let wrong_value = builder
                .duplicate_expression(
                    assignment.shape.duplicate,
                    assignment.shape.stored,
                    assignment.shape.test,
                    0,
                )
                .expect_err("the tested SSA value is part of the existing proof");
            assert!(matches!(wrong_value, ValueRenderFailure::Refusal(_)));
        },
    );
}

const LITERAL_BOOLEAN_DEBUG_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/cf09-literal-boolean-locals/original/debug/classes/jadx/tests/integration/loops/TestBreakWithLabel$TestCls.class"
);
const LITERAL_BOOLEAN_NO_DEBUG_FIXTURE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/cf09-literal-boolean-locals/original/no-debug/classes/jadx/tests/integration/loops/TestBreakWithLabel$TestCls.class"
);

fn literal_boolean_fixture_attempt(
    context: &IteratorTestContext,
    variable: LocalVariable,
    accesses: &[SlotUse],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let ir = context.analysis.ir();
    let declaration = ir.declaration().expect("fixture declaration");
    let ssa = ir.ssa().expect("fixture SSA");
    let code = ir.code().expect("fixture bytecode");
    let operations = Operations::of(code, ir.constant_pool());
    let descriptor = "([[II)Z";
    let facts = crate::facts::MethodFacts::new("test", descriptor, declaration.parameter_slots());
    let parameter_types = facts.parameter_types();
    let return_ty = return_type(descriptor);
    let fields = crate::field::Plan::empty();
    let resources = resource_slots(&context.regions);
    accumulates_boolean(
        variable,
        accesses,
        ssa,
        &operations,
        &context.reuse,
        &parameter_types,
        &fields,
        return_ty.as_ref(),
        declaration.parameter_slots(),
        &resources,
        !code.exception_handlers.is_empty(),
        &BTreeSet::new(),
        budget,
    )
}

#[test]
fn literal_only_boolean_local_uses_the_real_read_phi_and_closes_the_full_access_census() {
    for class in [
        LITERAL_BOOLEAN_DEBUG_FIXTURE,
        LITERAL_BOOLEAN_NO_DEBUG_FIXTURE,
    ] {
        let context = iterator_test_context(class, "test", "([[II)Z", 8);
        let ir = context.analysis.ir();
        let ssa = ir.ssa().expect("fixture SSA");
        let code = ir.code().expect("fixture bytecode");
        let operations = Operations::of(code, ir.constant_pool());
        let mut elided_cleanup = Vec::new();
        for region in &context.regions {
            region.elided_cleanup_bcis(&mut elided_cleanup);
        }
        let elided_cleanup = elided_cleanup.into_iter().collect::<BTreeSet<_>>();
        let uses = slot_uses(
            ssa,
            &operations,
            &context.reuse,
            &region_paths(&context.regions),
            &elided_cleanup,
        );
        let candidates = uses
            .iter()
            .filter(|(_, accesses)| {
                let writes = accesses
                    .iter()
                    .filter(|access| access.written.is_some())
                    .collect::<Vec<_>>();
                writes.len() == 2
                    && accesses.iter().any(|access| access.read.is_some())
                    && writes.iter().all(|access| {
                        let Some(stored) = access.stored.or(access.written) else {
                            return false;
                        };
                        let Definition::Instruction { bci, .. } = ssa.value(stored).def() else {
                            return false;
                        };
                        matches!(
                            operations.get(*bci),
                            Some(Operation::Push(ConstantValue::Int(0 | 1)))
                        )
                    })
            })
            .collect::<Vec<_>>();
        assert_eq!(
            candidates.len(),
            1,
            "fixture has one two-literal local with reads"
        );
        let variable = *candidates[0].0;
        let accesses = candidates[0].1.as_slice();
        assert_eq!(
            context.declarations.decided.get(&variable),
            Some(&Decided::Type(Type::Boolean)),
            "the whole declaration plan uses the literal-only proof"
        );

        let mut complete = child_array_test_budget();
        assert!(
            literal_boolean_fixture_attempt(&context, variable, accesses, &mut complete,)
                .expect("real fixture proof completes")
        );
        let proof_steps = complete.usage().analysis_steps;
        assert!(proof_steps > 1);

        // Removing one real write and duplicating the other cannot make the physical census
        // appear complete, even though the fabricated summary still has two writes.
        let mut omitted_duplicate = accesses.to_vec();
        let omitted_index = omitted_duplicate
            .iter()
            .position(|access| access.written.is_some())
            .expect("actual write row");
        omitted_duplicate.remove(omitted_index);
        let duplicate = omitted_duplicate
            .iter()
            .find(|access| access.written.is_some())
            .expect("the other actual write")
            .clone();
        omitted_duplicate.push(duplicate);
        let mut negative = child_array_test_budget();
        assert!(
            !literal_boolean_fixture_attempt(
                &context,
                variable,
                &omitted_duplicate,
                &mut negative,
            )
            .expect("misleading access summary is refused")
        );

        let mut pathless = accesses.to_vec();
        pathless
            .iter_mut()
            .find(|access| access.read.is_some())
            .expect("actual local read")
            .path = None;
        let mut negative = child_array_test_budget();
        assert!(
            !literal_boolean_fixture_attempt(&context, variable, &pathless, &mut negative,)
                .expect("pathless access is refused")
        );

        let cut = proof_steps - 1;
        let mut limits = child_array_test_budget().limits().clone();
        limits.analysis_steps = cut;
        let mut stopped = Budget::new(limits);
        assert!(matches!(
            literal_boolean_fixture_attempt(&context, variable, accesses, &mut stopped),
            Err(StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                ..
            })
        ));
        assert_eq!(stopped.usage().analysis_steps, cut);

        let token = jarde_reader::budget::CancellationToken::new();
        token.cancel();
        let mut cancelled =
            Budget::with_cancellation_token(child_array_test_budget().limits().clone(), token);
        assert!(matches!(
            literal_boolean_fixture_attempt(&context, variable, accesses, &mut cancelled),
            Err(StopReason::Cancelled { at: Some(_) })
        ));
        assert_eq!(cancelled.usage().analysis_steps, 0);
    }
}

fn prove_synthetic_array_compounds(
    descriptor: &[u8],
    max_stack: u16,
    max_locals: u16,
    code: &[u8],
    return_type: Option<&Type>,
) -> CompoundAssignments {
    let class = jarde_reader::classfile::test_class::single_method_floating(
        49,
        max_stack,
        max_locals,
        4,
        &0u32.to_be_bytes(),
        descriptor,
        code,
    );
    let desc = std::str::from_utf8(descriptor).unwrap();
    let (analysis, _) = analyze_test_method(&class, "method", desc, 8);
    let ir = analysis.ir();
    let ssa = ir.ssa().expect("synthetic method completes SSA");
    let decoded = ir.code().expect("synthetic method decodes Code");
    let operations = Operations::of(decoded, ir.constant_pool());
    let fields = field::Plan::empty();
    let mut budget = compound_test_budget(1 << 25);
    CompoundAssignments::prove(ssa, &operations, &fields, return_type, &mut budget)
        .expect("compound proof completes")
}

#[test]
fn array_compound_forged_counterexamples_are_strictly_refused() {
    // 1. Mismatched `dup2` wiring between load and store:
    //    `aload_0; iload_1; dup2; pop; iload_2; iaload; iconst_1; iadd; iastore; return`
    //    Here `dup2`'s top index copy is popped and replaced by `iload_2`, so load uses `arg2`
    //    while store uses `arg1`.
    let mismatched_index = [0x2a, 0x1b, 0x5c, 0x57, 0x1c, 0x2e, 0x04, 0x60, 0x4f, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([III)V", 8, 3, &mismatched_index, None);
    assert!(
        plan.updates.is_empty(),
        "mismatched dup2 index copy must NOT fold into CompoundUpdate::Array"
    );

    // 2. Swapped operands on non-commutative op (`rhs - a[i]`):
    //    `aload_0; iload_1; dup2; iaload; iload_2; swap; isub; iastore; return`
    let swapped_sub = [0x2a, 0x1b, 0x5c, 0x2e, 0x1c, 0x5f, 0x64, 0x4f, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([III)V", 8, 3, &swapped_sub, None);
    assert!(
        plan.updates.is_empty(),
        "swapped `rhs - a[i]` must NOT fold into `a[i] -= rhs`"
    );

    // 3. Narrow `byte[]`/`short[]`/`char[]` with wrong or missing narrowing conversion:
    //    - `byte[]` with `i2s` (0x93) instead of `i2b` (0x91)
    let byte_wrong_narrow = [0x2a, 0x1b, 0x5c, 0x33, 0x04, 0x60, 0x93, 0x54, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([BI)V", 6, 2, &byte_wrong_narrow, None);
    assert!(plan.updates.is_empty(), "byte[] with i2s must be refused");

    //    - `byte[]` missing `i2b`
    let byte_missing_narrow = [0x2a, 0x1b, 0x5c, 0x33, 0x04, 0x60, 0x54, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([BI)V", 6, 2, &byte_missing_narrow, None);
    assert!(
        plan.updates.is_empty(),
        "byte[] missing i2b must be refused"
    );

    //    - `short[]` with `i2b` (0x91) instead of `i2s` (0x93)
    let short_wrong_narrow = [0x2a, 0x1b, 0x5c, 0x35, 0x04, 0x60, 0x91, 0x56, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([SI)V", 6, 2, &short_wrong_narrow, None);
    assert!(plan.updates.is_empty(), "short[] with i2b must be refused");

    //    - `char[]` with `i2s` (0x93) instead of `i2c` (0x92)
    let char_wrong_narrow = [0x2a, 0x1b, 0x5c, 0x34, 0x04, 0x60, 0x93, 0x55, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([CI)V", 6, 2, &char_wrong_narrow, None);
    assert!(plan.updates.is_empty(), "char[] with i2s must be refused");

    // 4. `boolean[]` arithmetic/bitwise must be conservatively refused (`[Z` shares `baload`/`bastore`):
    let bool_add = [0x2a, 0x1b, 0x5c, 0x33, 0x04, 0x60, 0x91, 0x54, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([ZI)V", 6, 2, &bool_add, None);
    assert!(
        plan.updates.is_empty(),
        "boolean[] arithmetic must be refused"
    );
    let bool_and = [0x2a, 0x1b, 0x5c, 0x33, 0x1c, 0x7e, 0x54, 0xb1];
    let plan = prove_synthetic_array_compounds(b"([ZIZ)V", 6, 3, &bool_and, None);
    assert!(
        plan.updates.is_empty(),
        "boolean[] bitwise compound must be conservatively refused"
    );

    // 5. Forged expression-position `++ba[i]` missing `i2b` BEFORE `dup_x2`:
    //    `aload_0; iload_1; dup2; baload; iconst_1; iadd; dup_x2; bastore; ireturn`
    //    This returns un-truncated `int` (e.g. 128 instead of -128) and MUST be rejected!
    let forged_pre_byte_no_i2b = [0x2a, 0x1b, 0x5c, 0x33, 0x04, 0x60, 0x5b, 0x54, 0xac];
    let plan =
        prove_synthetic_array_compounds(b"([BI)I", 8, 2, &forged_pre_byte_no_i2b, Some(&Type::Int));
    assert!(
        plan.expr_updates.is_empty(),
        "forged ++ba[i] missing i2b before dup_x2 must be refused"
    );

    // 6. Forged `++ba[i]` with `i2b` placed AFTER `dup_x2` (returns un-truncated int!):
    //    `aload_0; iload_1; dup2; baload; iconst_1; iadd; dup_x2; i2b; bastore; ireturn`
    let forged_pre_byte_late_i2b = [0x2a, 0x1b, 0x5c, 0x33, 0x04, 0x60, 0x5b, 0x91, 0x54, 0xac];
    let plan = prove_synthetic_array_compounds(
        b"([BI)I",
        8,
        2,
        &forged_pre_byte_late_i2b,
        Some(&Type::Int),
    );
    assert!(
        plan.expr_updates.is_empty(),
        "forged ++ba[i] with i2b after dup_x2 must be refused"
    );

    // 7. Non-Form-2 `dup2_x2` (Form 1: 4 cat-1 values `[arr, idx, int, int]` -> 6 outputs):
    //    `aload_0; iload_1; dup2; iaload; iconst_1; dup2_x2; iadd; iastore; pop; pop; return`
    let dup2_x2_form1 = [
        0x2a, 0x1b, 0x5c, 0x2e, 0x04, 0x5e, 0x60, 0x4f, 0x57, 0x57, 0xb1,
    ];
    let plan = prove_synthetic_array_compounds(b"([II)V", 10, 2, &dup2_x2_form1, None);
    assert!(
        plan.expr_updates.is_empty() && plan.updates.is_empty(),
        "dup2_x2 Form 1 must be refused"
    );

    // 8. Positive controls: Cat-2 `dup2_x2` Form 2 (`l[i]++`, `++l[i]`, `d[i]--`, `++ba[i]`, `ba[i]++`):
    let post_long = [0x2a, 0x1b, 0x5c, 0x2f, 0x5e, 0x0a, 0x61, 0x50, 0xad];
    let plan = prove_synthetic_array_compounds(b"([JI)J", 10, 2, &post_long, Some(&Type::Long));
    assert_eq!(plan.expr_updates.len(), 1);
    let update = plan.expr_updates.values().next().unwrap();
    assert_eq!(update.element, ArrayCompoundElement::Long);
    assert_eq!(
        update.kind,
        ArrayExprKind::Postfix(PostfixDirection::Increment)
    );

    let pre_double = [0x2a, 0x1b, 0x5c, 0x31, 0x0f, 0x67, 0x5e, 0x52, 0xaf];
    let plan = prove_synthetic_array_compounds(b"([DI)D", 10, 2, &pre_double, Some(&Type::Double));
    assert_eq!(plan.expr_updates.len(), 1);
    let update = plan.expr_updates.values().next().unwrap();
    assert_eq!(update.element, ArrayCompoundElement::Double);
    assert_eq!(
        update.kind,
        ArrayExprKind::Prefix(PostfixDirection::Decrement)
    );

    let pre_byte = [0x2a, 0x1b, 0x5c, 0x33, 0x04, 0x60, 0x91, 0x5b, 0x54, 0xac];
    let plan = prove_synthetic_array_compounds(b"([BI)B", 8, 2, &pre_byte, Some(&Type::Byte));
    assert_eq!(plan.expr_updates.len(), 1);
    let update = plan.expr_updates.values().next().unwrap();
    assert_eq!(update.element, ArrayCompoundElement::Byte);
    assert_eq!(
        update.kind,
        ArrayExprKind::Prefix(PostfixDirection::Increment)
    );
    assert!(update.narrow.is_some());

    let post_byte = [0x2a, 0x1b, 0x5c, 0x33, 0x5b, 0x04, 0x60, 0x91, 0x54, 0xac];
    let plan = prove_synthetic_array_compounds(b"([BI)B", 8, 2, &post_byte, Some(&Type::Byte));
    assert_eq!(plan.expr_updates.len(), 1);
    let update = plan.expr_updates.values().next().unwrap();
    assert_eq!(update.element, ArrayCompoundElement::Byte);
    assert_eq!(
        update.kind,
        ArrayExprKind::Postfix(PostfixDirection::Increment)
    );
    assert!(update.narrow.is_some());
}
