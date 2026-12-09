use super::*;
use jarde_reader::budget::{BudgetDimension, CancellationToken};
use jarde_reader::ledger::{
    LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn with_builder(test: impl FnOnce(&mut Builder<'_>, ValueId, u32, u32)) {
    let code = [
        0x08, 0x3c, 0x1b, 0x1b, 0x84, 1, 1, 0x04, 0x60, 0x60, 0x3c, 0x1b, 0xac,
    ];
    let class = source_class(&code);
    with_fixture_builder(&class, "method", test);
}

fn with_fixture_builder(
    class: &[u8],
    method: &str,
    test: impl FnOnce(&mut Builder<'_>, ValueId, u32, u32),
) {
    let context = iterator_test_context(class, method, "(I)I", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let code = ir.code().unwrap();
    let operations = Operations::of(code, ir.constant_pool());
    let chains = crate::concat::Plan::empty();
    let sites = crate::init::Sites::empty();
    let fields = field::Plan::empty();
    let arrays = ArrayInitializers::default();
    let field_copies = FieldCopies::default();
    let prologues = crate::init::Prologues::none();
    let enums = crate::enumswitch::Plan::empty();
    let parameter_types = BTreeMap::from([(0, Type::Int)]);
    let mut setup = child_array_test_budget();
    let mut budget = child_array_test_budget();
    let owner = ir.declaration().unwrap().class_name().to_unicode().unwrap();
    let mut builder = compound_test_builder(
        ir.canonical().unwrap(),
        ssa,
        code,
        &operations,
        ir.constant_pool(),
        ir.bootstrap_methods(),
        ir.direct_super_class(),
        ir.direct_interfaces(),
        ir.class_methods(),
        &chains,
        &context.regions,
        &context.names,
        &context.reuse,
        &parameter_types,
        &sites,
        &fields,
        &arrays,
        &field_copies,
        &prologues,
        &enums,
        1,
        Some(Type::Int),
        Some(&owner),
        &mut setup,
        &mut budget,
    );
    let block = &ssa.blocks()[0];
    let load = block
        .instructions()
        .iter()
        .find(|instruction| {
            matches!(
                operations.get(instruction.bci()),
                Some(Operation::Load { slot: 1 })
            )
        })
        .unwrap();
    let saved = one_stack_output(load).unwrap().1;
    let producer = load.bci();
    let reader = block
        .instructions()
        .iter()
        .rev()
        .find(|instruction| {
            matches!(
                operations.get(instruction.bci()),
                Some(Operation::Store { slot: 1 })
            )
        })
        .unwrap()
        .bci();
    let entry = block
        .entry()
        .iter()
        .find(|(slot, _)| *slot == Slot::Local(0))
        .unwrap()
        .1;
    // A genuine prior commit, independent of the proposed Load value. The proof must preserve
    // the existing declaration and binding even if its last budget charge or poll stops it.
    assert!(
        builder
            .bind_value(BindingPlan {
                value: entry,
                anchor: producer,
                producer,
                name: "earlier".to_owned(),
            })
            .unwrap()
    );
    assert!(builder.bindings.contains_key(&entry));
    assert!(
        matches!(builder.stmts.last().map(|stmt| &stmt.kind), Some(StmtKind::Declare { name, .. }) if name == "earlier")
    );
    *builder.budget = child_array_test_budget();
    test(&mut builder, saved, producer, reader);
}

fn source_class(code: &[u8]) -> Vec<u8> {
    jarde_reader::classfile::test_class::single_method_floating(
        49,
        16,
        2,
        4,
        &0u32.to_be_bytes(),
        b"(I)I",
        code,
    )
}

#[derive(Debug)]
struct CancelAt {
    charges: AtomicUsize,
    at: Option<usize>,
    token: CancellationToken,
}
impl LedgerObserver for CancelAt {
    fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
        if matches!(site, LedgerSite::Charge(_)) {
            let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
            if self.at == Some(count) {
                self.token.cancel();
            }
        }
    }
    fn refusal(&self, _: LedgerSite, _: Option<BudgetDimension>) {}
}

#[test]
fn source_local_snapshot_exact_analysis_ir_limits_and_every_cancellation_keep_prior_commit() {
    with_builder(|builder, saved, producer, reader| {
        let before = compound_trial_state(builder);
        let observer = Arc::new(CancelAt {
            charges: AtomicUsize::new(0),
            at: None,
            token: CancellationToken::new(),
        });
        builder.budget.with_ledger(
            OperationLedger::new(builder.budget).with_observer(observer.clone()),
            UsageOwner::Methods,
        );
        assert_eq!(
            builder.source_local_snapshot(saved, producer, reader),
            Ok(true)
        );
        assert_eq!(compound_trial_state(builder), before);
        let analysis = builder.budget.usage().analysis_steps;
        let ir = builder.budget.usage().ir_items;
        let charges = observer.charges.load(Ordering::SeqCst);
        assert!(analysis > 0 && ir > 0 && charges > 2);
        let baseline = builder.budget.limits().clone();
        for dimension in [BudgetDimension::AnalysisSteps, BudgetDimension::IrItems] {
            let count = match dimension {
                BudgetDimension::AnalysisSteps => analysis,
                _ => ir,
            };
            for limit in [count - 1, count] {
                let mut limits = baseline.clone();
                match dimension {
                    BudgetDimension::AnalysisSteps => limits.analysis_steps = limit,
                    BudgetDimension::IrItems => limits.ir_items = limit,
                    _ => unreachable!(),
                }
                *builder.budget = Budget::new(limits);
                let result = builder.source_local_snapshot(saved, producer, reader);
                if limit == count {
                    assert_eq!(result, Ok(true), "exact {dimension:?} boundary");
                } else {
                    assert!(
                        matches!(result, Err(StopReason::Budget { dimension: actual, limit: actual_limit, written: 0, .. })
                        if actual == dimension && actual_limit == limit),
                        "{result:?}"
                    );
                }
                let used = match dimension {
                    BudgetDimension::AnalysisSteps => builder.budget.usage().analysis_steps,
                    _ => builder.budget.usage().ir_items,
                };
                assert_eq!(used, limit);
                assert_eq!(compound_trial_state(builder), before);
            }
        }
        for cancel_at in 1..=charges {
            let token = CancellationToken::new();
            let observer = Arc::new(CancelAt {
                charges: AtomicUsize::new(0),
                at: Some(cancel_at),
                token: token.clone(),
            });
            *builder.budget = Budget::with_cancellation_token(baseline.clone(), token);
            builder.budget.with_ledger(
                OperationLedger::new(builder.budget).with_observer(observer.clone()),
                UsageOwner::Methods,
            );
            assert!(
                matches!(
                    builder.source_local_snapshot(saved, producer, reader),
                    Err(StopReason::Cancelled { at: Some(_) })
                ),
                "charge {cancel_at}/{charges}"
            );
            assert_eq!(observer.charges.load(Ordering::SeqCst), cancel_at);
            assert_eq!(compound_trial_state(builder), before);
        }
    });
}

#[test]
fn source_local_snapshot_rejects_a_preexisting_bound_terminal_tree_without_mutation() {
    with_builder(|builder, saved, producer, reader| {
        let prefix: Vec<_> = builder
            .instructions
            .range(..producer)
            .map(|(_, instruction)| (**instruction).clone())
            .collect();
        for instruction in &prefix {
            builder.instruction(instruction).unwrap();
        }
        assert!(
            builder
                .bind_value(BindingPlan {
                    value: saved,
                    anchor: producer,
                    producer,
                    name: "alreadySaved".to_owned(),
                })
                .unwrap()
        );
        let before = compound_trial_state(builder);
        assert_eq!(
            builder.source_local_snapshot(saved, producer, reader),
            Ok(false)
        );
        assert_eq!(compound_trial_state(builder), before);
        assert!(builder.bindings.contains_key(&saved));
    });
}

#[test]
fn stable_balanced_source_trees_have_exact_linear_endpoint_cost_and_no_allocations() {
    fn balanced(code: &mut Vec<u8>, levels: usize) {
        if levels == 0 {
            code.push(0x1b);
        } else {
            balanced(code, levels - 1);
            balanced(code, levels - 1);
            code.push(0x60);
        }
    }
    for levels in [5, 8] {
        let mut code = vec![0x08, 0x3c];
        balanced(&mut code, levels);
        code.extend([0x3c, 0x1b, 0xac]);
        let class = source_class(&code);
        with_fixture_builder(&class, "method", |builder, _, _, reader| {
            let before = compound_trial_state(builder);
            let block = &builder.ssa.blocks()[0];
            assert_eq!(builder.canonical.blocks().len(), 1);
            assert!(builder.canonical.edges().is_empty());
            let loads: Vec<_> = block
                .instructions()
                .iter()
                .filter(|instruction| {
                    instruction.bci() < reader
                        && matches!(
                            builder.operations.get(instruction.bci()),
                            Some(Operation::Load { slot: 1 })
                        )
                })
                .map(|load| {
                    (
                        one_stack_output(load).unwrap().1,
                        load.bci(),
                        2 + load.reads().len() + load.writes().len(),
                    )
                })
                .collect();
            assert_eq!(loads.len(), 1usize << levels);
            let expected_steps: u64 = loads.iter().map(|(_, _, steps)| *steps as u64).sum();
            assert_eq!(expected_steps, 4 * (1u64 << levels));
            for (saved, producer, _) in loads {
                assert_eq!(
                    builder.source_local_snapshot(saved, producer, reader),
                    Ok(false)
                );
            }
            assert_eq!(
                builder.budget.usage().ir_items,
                0,
                "stable leaves cannot allocate a prefix map or load list"
            );
            assert_eq!(
                builder.budget.usage().analysis_steps,
                expected_steps,
                "32/256 stable leaves pay exactly four endpoint checks each"
            );
            assert_eq!(compound_trial_state(builder), before);
        });
    }
}

// Same constant-pool, Code and LVT layout as the public Engine generator, with actual encoded
// rows. iterator_test_context reads those bytes and invokes the production reuse::plan path.
fn debug_source_class(read_updated: bool) -> Vec<u8> {
    fn u16b(out: &mut Vec<u8>, n: u16) {
        out.extend(n.to_be_bytes());
    }
    fn u32b(out: &mut Vec<u8>, n: u32) {
        out.extend(n.to_be_bytes());
    }
    fn utf8(out: &mut Vec<u8>, text: &str) {
        out.push(1);
        u16b(out, text.len().try_into().unwrap());
        out.extend(text.as_bytes());
    }
    let original = [
        0x08, 0x3b, 0x1a, 0x1a, 0x84, 0, 1, 0x04, 0x60, 0x60, 0x3b, 0x1a, 0xac,
    ];
    let consumed = [
        0x08, 0x3b, 0x1a, 0x1a, 0x84, 0, 1, 0x1a, 0x04, 0x60, 0x60, 0x60, 0x3b, 0x1a, 0xac,
    ];
    let (class, code, rows): (&str, &[u8], [(u16, u16); 2]) = if read_updated {
        ("OwnedSplitSourceIdentity", &consumed, [(2, 10), (13, 2)])
    } else {
        ("SplitSourceIdentity", &original, [(2, 8), (11, 2)])
    };
    let mut out = 0xcafebabe_u32.to_be_bytes().to_vec();
    for n in [0, 49, 12] {
        u16b(&mut out, n);
    }
    utf8(&mut out, class);
    out.push(7);
    u16b(&mut out, 1);
    utf8(&mut out, "java/lang/Object");
    out.push(7);
    u16b(&mut out, 3);
    for text in [
        "compute",
        "()I",
        "Code",
        "LocalVariableTable",
        "I",
        "before",
        "after",
    ] {
        utf8(&mut out, text);
    }
    for n in [0x21, 2, 4, 0, 0, 1, 0x09, 5, 6, 1, 7] {
        u16b(&mut out, n);
    }
    u32b(&mut out, 40 + code.len() as u32);
    u16b(&mut out, 16);
    u16b(&mut out, 4);
    u32b(&mut out, code.len() as u32);
    out.extend(code);
    for n in [0, 1, 8] {
        u16b(&mut out, n);
    }
    u32b(&mut out, 22);
    u16b(&mut out, 2);
    for (index, (start, length)) in rows.into_iter().enumerate() {
        for n in [start, length, 10 + index as u16, 9, 0] {
            u16b(&mut out, n);
        }
    }
    u16b(&mut out, 0);
    out
}

#[test]
fn source_local_debug_controls_have_actual_unnamed_and_split_reuse_evidence() {
    for read_updated in [false, true] {
        let class = debug_source_class(read_updated);
        let context = iterator_test_context(&class, "compute", "()I", 8);
        let ir = context.analysis.ir();
        let ssa = ir.ssa().unwrap();
        let operations = Operations::of(ir.code().unwrap(), ir.constant_pool());
        let debug = iterator_test_debug_locals(ir.code().unwrap());
        assert_eq!(
            debug.iter().map(DebugLocal::range).collect::<Vec<_>>(),
            if read_updated {
                vec![Some((2, 12)), Some((13, 15))]
            } else {
                vec![Some((2, 10)), Some((11, 13))]
            }
        );
        assert_eq!(ir.canonical().unwrap().blocks().len(), 1);
        let block = &ssa.blocks()[0];
        let update = block
            .instructions()
            .iter()
            .find(|instruction| {
                matches!(
                    operations.get(instruction.bci()),
                    Some(Operation::Increment { slot: 0, .. })
                )
            })
            .unwrap();
        let [(Slot::Local(0), updated)] = update.writes() else {
            panic!("one real iinc local write")
        };
        let final_load = block
            .instructions()
            .iter()
            .rev()
            .find(|instruction| {
                matches!(
                    operations.get(instruction.bci()),
                    Some(Operation::Load { slot: 0 })
                )
            })
            .unwrap();
        if read_updated {
            let [use_] = ssa.value(*updated).uses() else {
                panic!("the added load is iinc's only reader")
            };
            let load = block
                .instructions()
                .iter()
                .find(|instruction| Some(instruction.bci()) == use_.bci())
                .unwrap();
            assert_eq!(load.reads(), &[(Slot::Local(0), *updated)]);
            assert!(matches!(
                operations.get(load.bci()),
                Some(Operation::Load { slot: 0 })
            ));
            assert_eq!(
                context.reuse.evidence().first(),
                Some(&SlotEvidence::Split(vec![
                    Some(JvmBytes::from_unicode("before")),
                    Some(JvmBytes::from_unicode("after")),
                ]))
            );
            assert_eq!(
                context.reuse.variable_at(0, update.bci()),
                Some(LocalVariable::new(0, 0))
            );
            assert_eq!(
                context.reuse.variable_at(0, final_load.bci()),
                Some(LocalVariable::new(0, 1))
            );
            assert_eq!(context.names.text(LocalVariable::new(0, 0)), Some("before"));
            assert_eq!(context.names.text(LocalVariable::new(0, 1)), Some("after"));
        } else {
            assert!(
                ssa.value(*updated).uses().is_empty(),
                "the original iinc result has no local read owner"
            );
            assert_eq!(
                context.reuse.evidence().first(),
                Some(&SlotEvidence::Unnamed)
            );
            assert_eq!(
                context.reuse.variable_at(0, update.bci()),
                Some(LocalVariable::whole(0))
            );
            assert_eq!(
                context.reuse.variable_at(0, final_load.bci()),
                Some(LocalVariable::whole(0))
            );
            assert_eq!(context.names.text(LocalVariable::whole(0)), Some("local0"));
        }
    }
}

fn recover_single_method_class(
    descriptor: &[u8],
    max_stack: u16,
    max_locals: u16,
    code: &[u8],
) -> crate::report::RecoveryReport {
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
    let context = iterator_test_context(&class, "method", desc, 8);
    let ir = context.analysis.ir();
    let declaration = ir.declaration().unwrap();
    let method_facts =
        crate::facts::MethodFacts::new("method", desc, declaration.parameter_slots())
            .with_access_flags(declaration.access_flags());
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
    );
    let mut budget = child_array_test_budget();
    crate::report::recover(&request, &mut budget)
}

#[test]
fn indirect_snapshot_recovers_eval_order_postfix_narrow_and_cat2_dup2() {
    // 1. C5::evalOrder: `int y = x + (x = 10) + x; return y * 100 + x;`
    //    0: iload_0; 1: bipush 10; 3: dup; 4: istore_0; 5: iadd; 6: iload_0; 7: iadd;
    //    8: istore_1; 9: iload_1; 10: bipush 100; 12: imul; 13: iload_0; 14: iadd; 15: ireturn
    let eval_order = [
        0x1a, 0x10, 10, 0x59, 0x3b, 0x60, 0x1a, 0x60, 0x3c, 0x1b, 0x10, 100, 0x68, 0x1a, 0x60, 0xac,
    ];
    let report = recover_single_method_class(b"(I)I", 4, 2, &eval_order);
    assert!(
        !report.text.contains("@bytecode"),
        "evalOrder must recover without fallback:\n{}",
        report.text
    );
    assert!(
        report.text.contains("int saved0 = arg0;") && report.text.contains("arg0 = 10;"),
        "expected snapshot before overwrite:\n{}",
        report.text
    );

    // 2. `x++ + ++x + x`
    let post_pre = [0x1a, 0x84, 0, 1, 0x84, 0, 1, 0x1a, 0x60, 0x1a, 0x60, 0xac];
    let report = recover_single_method_class(b"(I)I", 4, 1, &post_pre);
    assert!(
        !report.text.contains("@bytecode"),
        "x++ + ++x + x must recover:\n{}",
        report.text
    );
    assert!(
        report.text.contains("int saved0 = arg0;"),
        "expected snapshot in x++ + ++x + x:\n{}",
        report.text
    );

    // 3. `x + x++ + x` (two stale sibling loads in the same expression)
    let add_post = [0x1a, 0x1a, 0x84, 0, 1, 0x60, 0x1a, 0x60, 0xac];
    let report = recover_single_method_class(b"(I)I", 4, 1, &add_post);
    assert!(
        !report.text.contains("@bytecode"),
        "x + x++ + x must recover:\n{}",
        report.text
    );
    assert!(
        report.text.contains("int saved0 = arg0;") && report.text.contains("int saved1 = arg0;"),
        "expected both stale sibling snapshots:\n{}",
        report.text
    );

    // 4. Cat-2 `long`: `x + (x = 1L) + x` using `dup2` Form 2 (0x5c)
    //    0: lload_0; 1: lconst_1; 2: dup2; 3: lstore_0; 4: ladd; 5: lload_0; 6: ladd; 7: lreturn
    let long_eval = [0x1e, 0x0a, 0x5c, 0x3f, 0x61, 0x1e, 0x61, 0xad];
    let report = recover_single_method_class(b"(J)J", 6, 2, &long_eval);
    assert!(
        !report.text.contains("@bytecode"),
        "long dup2 Form 2 must recover:\n{}",
        report.text
    );
    assert!(
        report.text.contains("long saved0 = arg0;") && report.text.contains("arg0 = 1L;"),
        "expected long snapshot:\n{}",
        report.text
    );

    // 5. Cat-2 `double`: `x + (x = 1.0) + x` using `dup2` Form 2 (0x5c)
    let double_eval = [0x26, 0x0f, 0x5c, 0x47, 0x63, 0x26, 0x63, 0xaf];
    let report = recover_single_method_class(b"(D)D", 6, 2, &double_eval);
    assert!(
        !report.text.contains("@bytecode"),
        "double dup2 Form 2 must recover:\n{}",
        report.text
    );
    assert!(
        report.text.contains("double saved0 = arg0;") && report.text.contains("arg0 = "),
        "expected double snapshot:\n{}",
        report.text
    );

    // 6. Narrow `byte`/`short`/`char`: `b++ + b` (`i2b`/`i2s`/`i2c` + `istore_0`)
    for (desc, conv_op, ty_spell) in [
        (&b"(B)I"[..], 0x91u8, "byte"),
        (&b"(S)I"[..], 0x93u8, "short"),
        (&b"(C)I"[..], 0x92u8, "char"),
    ] {
        let narrow = [0x1a, 0x1a, 0x04, 0x60, conv_op, 0x3b, 0x1a, 0x60, 0xac];
        let report = recover_single_method_class(desc, 4, 1, &narrow);
        assert!(
            !report.text.contains("@bytecode"),
            "{ty_spell} b++ + b must recover:\n{}",
            report.text
        );
        assert!(
            report.text.contains(&format!("{ty_spell} saved0 = arg0;")),
            "expected {ty_spell} snapshot:\n{}",
            report.text
        );
    }
}

#[test]
fn indirect_snapshot_respects_short_circuit_gate_in_non_entry_block() {
    // Equivalent of:
    //   if (arg0 && (arg1 + (arg1 = 10) + arg1 > 0)) { return arg1 + 1; }
    //   return arg1;
    //  0: iload_0
    //  1: ifeq +18 (19)
    //  4: iload_1
    //  5: bipush 10
    //  7: dup
    //  8: istore_1
    //  9: iadd
    // 10: iload_1
    // 11: iadd
    // 12: ifle +7 (19)
    // 15: iload_1
    // 16: iconst_1
    // 17: iadd
    // 18: ireturn
    // 19: iload_1
    // 20: ireturn
    let code = [
        0x1a, 0x99, 0x00, 0x12, // 0: iload_0; 1: ifeq -> 19
        0x1b, 0x10, 10, 0x59, 0x3c, 0x60, 0x1b, 0x60, // 4..11: arg1 + (arg1 = 10) + arg1
        0x9e, 0x00, 0x07, // 12: ifle -> 19
        0x1b, 0x04, 0x60, 0xac, // 15..18: return arg1 + 1
        0x1b, 0xac, // 19..20: return arg1
    ];
    let report = recover_single_method_class(b"(ZI)I", 4, 2, &code);
    assert!(
        !report.text.contains("@bytecode"),
        "short-circuit gated snapshot must recover cleanly:\n{}",
        report.text
    );
    let if_pos = report
        .text
        .find("if (arg0)")
        .expect("outer short-circuit guard must stay statement-level `if (arg0)`");
    let saved_pos = report
        .text
        .find("int saved0 = arg1;")
        .expect("snapshot declaration must be present");
    assert!(
        saved_pos > if_pos,
        "snapshot declaration must stay INSIDE `if (arg0)`, never hoisted across the gate:\n{}",
        report.text
    );
}

#[test]
fn indirect_snapshot_refuses_sibling_operation_other_without_dead_saved_declaration() {
    // 1. Intervening unmodeled `Operation::Other` (`nop` 0x00) between the load and its terminal
    //    consumer must refuse without leaving a dead `saved0` declaration behind.
    let intervening_other = [0x1a, 0x00, 0x10, 10, 0x59, 0x3b, 0x60, 0x1a, 0x60, 0xac];
    let report = recover_single_method_class(b"(I)I", 4, 1, &intervening_other);
    assert!(
        report.text.contains("@bytecode"),
        "intervening Operation::Other must remain refused:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("saved0"),
        "refused intervening Operation::Other must NOT leave a dead `saved0` declaration:\n{}",
        report.text
    );

    // 2. Sibling operand that fails Java numeric typing (boolean `arg0` fed into `iadd` beside an
    //    overwritten int `arg1`) must refuse without publishing a dead `saved0` declaration.
    let bad_sibling_bool = [0x1b, 0x10, 10, 0x59, 0x3c, 0x60, 0x1a, 0x60, 0xac];
    let report = recover_single_method_class(b"(ZI)I", 4, 2, &bad_sibling_bool);
    assert!(
        report.text.contains("@bytecode"),
        "boolean sibling in arithmetic must remain refused:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("saved0"),
        "refused sibling operand must NOT leave a dead `saved0` declaration:\n{}",
        report.text
    );

    // 3. Sibling unpresentable signaling/payload NaN constant (`0x7fc0_0001`, cp #20 in
    //    `single_method_floating`) must refuse without publishing a dead `saved0` declaration.
    let payload_nan_class = jarde_reader::classfile::test_class::single_method_floating(
        49,
        4,
        1,
        4,
        &0x7fc0_0001u32.to_be_bytes(),
        b"(F)F",
        &[0x22, 0x0c, 0x59, 0x43, 0x62, 0x12, 20, 0x62, 0xae],
    );
    let context = iterator_test_context(&payload_nan_class, "method", "(F)F", 8);
    let ir = context.analysis.ir();
    let decl = ir.declaration().unwrap();
    let method_facts = crate::facts::MethodFacts::new("method", "(F)F", decl.parameter_slots())
        .with_access_flags(decl.access_flags());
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
    );
    let mut budget = child_array_test_budget();
    let report = crate::report::recover(&request, &mut budget);
    assert!(
        report.text.contains("@bytecode"),
        "unpresentable NaN sibling must remain refused:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("saved0"),
        "refused NaN sibling must NOT leave a dead `saved0` declaration:\n{}",
        report.text
    );
}

#[test]
fn indirect_snapshot_obeys_budget_and_cancellation_without_mutation() {
    let code = [0x1a, 0x10, 10, 0x59, 0x3b, 0x60, 0x1a, 0x60, 0xac];
    let class = source_class(&code);
    let context = iterator_test_context(&class, "method", "(I)I", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let code_facts = ir.code().unwrap();
    let operations = Operations::of(code_facts, ir.constant_pool());
    let chains = crate::concat::Plan::empty();
    let sites = crate::init::Sites::empty();
    let fields = field::Plan::empty();
    let arrays = ArrayInitializers::default();
    let field_copies = FieldCopies::default();
    let prologues = crate::init::Prologues::none();
    let enums = crate::enumswitch::Plan::empty();
    let parameter_types = BTreeMap::from([(0, Type::Int)]);
    let mut setup = child_array_test_budget();
    let mut budget = child_array_test_budget();
    let owner = ir.declaration().unwrap().class_name().to_unicode().unwrap();
    let mut builder = compound_test_builder(
        ir.canonical().unwrap(),
        ssa,
        code_facts,
        &operations,
        ir.constant_pool(),
        ir.bootstrap_methods(),
        ir.direct_super_class(),
        ir.direct_interfaces(),
        ir.class_methods(),
        &chains,
        &context.regions,
        &context.names,
        &context.reuse,
        &parameter_types,
        &sites,
        &fields,
        &arrays,
        &field_copies,
        &prologues,
        &enums,
        1,
        Some(Type::Int),
        Some(&owner),
        &mut setup,
        &mut budget,
    );
    let block = &ssa.blocks()[0];
    let load = &block.instructions()[0];
    let saved = one_stack_output(load).unwrap().1;
    let producer = load.bci();
    let reader = block.instructions().last().unwrap().bci();
    let absorbed = BTreeSet::new();

    // Exact budget boundary + zero mutation on proof and on stop.
    let before = compound_trial_state(&builder);
    *builder.budget = child_array_test_budget();
    assert_eq!(
        builder.indirect_overwritten_local_snapshot(saved, producer, reader, &absorbed),
        Ok(true)
    );
    assert_eq!(compound_trial_state(&builder), before);
    let analysis = builder.budget.usage().analysis_steps;
    let ir_items = builder.budget.usage().ir_items;
    assert!(analysis > 0 && ir_items > 0);

    let mut tight = builder.budget.limits().clone();
    tight.analysis_steps = analysis - 1;
    *builder.budget = Budget::new(tight);
    assert!(matches!(
        builder.indirect_overwritten_local_snapshot(saved, producer, reader, &absorbed),
        Err(StopReason::Budget {
            dimension: BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    assert_eq!(compound_trial_state(&builder), before);

    let token = CancellationToken::new();
    token.cancel();
    *builder.budget =
        Budget::with_cancellation_token(child_array_test_budget().limits().clone(), token);
    assert!(matches!(
        builder.indirect_overwritten_local_snapshot(saved, producer, reader, &absorbed),
        Err(StopReason::Cancelled { .. })
    ));
    assert_eq!(compound_trial_state(&builder), before);
}

fn build_snapshot_counterexample_class(
    descriptor: &[u8],
    max_stack: u16,
    max_locals: u16,
    code: &[u8],
    bad_class_name: &[u8],
) -> Vec<u8> {
    fn u16b(out: &mut Vec<u8>, n: u16) {
        out.extend_from_slice(&n.to_be_bytes());
    }
    fn u32b(out: &mut Vec<u8>, n: u32) {
        out.extend_from_slice(&n.to_be_bytes());
    }
    fn utf8(out: &mut Vec<u8>, text: &[u8]) {
        out.push(1);
        u16b(out, u16::try_from(text.len()).unwrap());
        out.extend_from_slice(text);
    }
    fn class(out: &mut Vec<u8>, name_idx: u16) {
        out.push(7);
        u16b(out, name_idx);
    }
    fn nat(out: &mut Vec<u8>, name_idx: u16, desc_idx: u16) {
        out.push(12);
        u16b(out, name_idx);
        u16b(out, desc_idx);
    }
    fn methodref(out: &mut Vec<u8>, class_idx: u16, nat_idx: u16) {
        out.push(10);
        u16b(out, class_idx);
        u16b(out, nat_idx);
    }

    // Constant pool:
    //  1: Utf8 "Test"
    //  2: Class #1
    //  3: Utf8 "java/lang/Object"
    //  4: Class #3
    //  5: Utf8 "method"
    //  6: Utf8 <descriptor>
    //  7: Utf8 "Code"
    //  8: Utf8 <bad_class_name>
    //  9: Class #8
    // 10: Utf8 "takesBool"
    // 11: Utf8 "(Z)I"
    // 12: NameAndType #10:#11
    // 13: Methodref #2.#12  -> Test.takesBool(Z)I
    // 14: Utf8 "hashCode"
    // 15: Utf8 "()I"
    // 16: NameAndType #14:#15
    // 17: Methodref #4.#16  -> java/lang/Object.hashCode()I
    // 18: Utf8 "takesIntBool"
    // 19: Utf8 "(IZ)I"
    // 20: NameAndType #18:#19
    // 21: Methodref #2.#20  -> Test.takesIntBool(IZ)I
    let mut out = 0xcafebabe_u32.to_be_bytes().to_vec();
    u16b(&mut out, 0);
    u16b(&mut out, 49); // Java 5 (no StackMapTable required)
    u16b(&mut out, 22);
    utf8(&mut out, b"Test"); // 1
    class(&mut out, 1); // 2
    utf8(&mut out, b"java/lang/Object"); // 3
    class(&mut out, 3); // 4
    utf8(&mut out, b"method"); // 5
    utf8(&mut out, descriptor); // 6
    utf8(&mut out, b"Code"); // 7
    utf8(&mut out, bad_class_name); // 8
    class(&mut out, 8); // 9
    utf8(&mut out, b"takesBool"); // 10
    utf8(&mut out, b"(Z)I"); // 11
    nat(&mut out, 10, 11); // 12
    methodref(&mut out, 2, 12); // 13
    utf8(&mut out, b"hashCode"); // 14
    utf8(&mut out, b"()I"); // 15
    nat(&mut out, 14, 15); // 16
    methodref(&mut out, 4, 16); // 17
    utf8(&mut out, b"takesIntBool"); // 18
    utf8(&mut out, b"(IZ)I"); // 19
    nat(&mut out, 18, 19); // 20
    methodref(&mut out, 2, 20); // 21

    u16b(&mut out, 0x0021); // public super
    u16b(&mut out, 2); // this_class
    u16b(&mut out, 4); // super_class
    u16b(&mut out, 0); // interfaces_count
    u16b(&mut out, 0); // fields_count
    u16b(&mut out, 1); // methods_count
    u16b(&mut out, 0x0009); // public static
    u16b(&mut out, 5); // name "method"
    u16b(&mut out, 6); // descriptor
    u16b(&mut out, 1); // attributes_count
    u16b(&mut out, 7); // "Code"
    u32b(&mut out, 12 + u32::try_from(code.len()).unwrap());
    u16b(&mut out, max_stack);
    u16b(&mut out, max_locals);
    u32b(&mut out, u32::try_from(code.len()).unwrap());
    out.extend_from_slice(code);
    u16b(&mut out, 0); // exception_table_length
    u16b(&mut out, 0); // code attributes_count
    u16b(&mut out, 0); // class attributes_count
    out
}

fn recover_custom_class(bytes: &[u8], descriptor: &str) -> crate::report::RecoveryReport {
    let context = iterator_test_context(bytes, "method", descriptor, 8);
    let ir = context.analysis.ir();
    let decl = ir.declaration().unwrap();
    let method_facts = crate::facts::MethodFacts::new("method", descriptor, decl.parameter_slots())
        .with_access_flags(decl.access_flags());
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
    );
    let mut budget = child_array_test_budget();
    crate::report::recover(&request, &mut budget)
}

#[test]
fn indirect_snapshot_refuses_all_four_reviewer_dead_saved_leaks_and_iaload_narrow() {
    // 1. `boolean[]` `baload` in arithmetic (`([ZI)I`: `x + (x = 10) + ba[0]`)
    //    0: iload_1; 1: bipush 10; 3: dup; 4: istore_1; 5: iadd; 6: aload_0; 7: iconst_0;
    //    8: baload; 9: iadd; 10: ireturn
    let bool_arr_arith = [
        0x1b, 0x10, 10, 0x59, 0x3c, 0x60, 0x2a, 0x03, 0x33, 0x60, 0xac,
    ];
    let report = recover_single_method_class(b"([ZI)I", 4, 2, &bool_arr_arith);
    assert!(
        report.text.contains("@bytecode") && !report.text.contains("saved0"),
        "boolean[] baload in arithmetic must refuse with ZERO dead saved0:\n{}",
        report.text
    );

    // 2. Unspellable `CheckCast` (`(Ljava/lang/Object;I)I`: `x + (x = 10) + ((1BadClass) o).hashCode()`)
    //    0: iload_1; 1: bipush 10; 3: dup; 4: istore_1; 5: iadd; 6: aload_0;
    //    7: checkcast #9 ("1BadClass"); 10: invokevirtual #17 (Object.hashCode); 13: iadd; 14: ireturn
    let unspellable_cast = [
        0x1b, 0x10, 10, 0x59, 0x3c, 0x60, 0x2a, 0xc0, 0x00, 0x09, 0xb6, 0x00, 0x11, 0x60, 0xac,
    ];
    let bytes = build_snapshot_counterexample_class(
        b"(Ljava/lang/Object;I)I",
        4,
        2,
        &unspellable_cast,
        b"1BadClass",
    );
    let report = recover_custom_class(&bytes, "(Ljava/lang/Object;I)I");
    assert!(
        report.text.contains("@bytecode") && !report.text.contains("saved0"),
        "unspellable CheckCast sibling must refuse with ZERO dead saved0:\n{}",
        report.text
    );

    // 3. `Invoke` argument type mismatch (`(I)I`: `x + (x = 10) + takesBool(2)`)
    //    0: iload_0; 1: bipush 10; 3: dup; 4: istore_0; 5: iadd; 6: iconst_2;
    //    7: invokestatic #13 (Test.takesBool(Z)I); 10: iadd; 11: ireturn
    let bad_invoke_arg = [
        0x1a, 0x10, 10, 0x59, 0x3b, 0x60, 0x05, 0xb8, 0x00, 0x0d, 0x60, 0xac,
    ];
    let bytes =
        build_snapshot_counterexample_class(b"(I)I", 4, 1, &bad_invoke_arg, b"java/lang/Object");
    let report = recover_custom_class(&bytes, "(I)I");
    assert!(
        report.text.contains("@bytecode") && !report.text.contains("saved0"),
        "Invoke arg type mismatch (int 2 into Z) must refuse with ZERO dead saved0:\n{}",
        report.text
    );

    // 4. Mismatched `ArrayStore` opcode (`([II)V`: `bastore` on `int[]` with index `x + (x = 10) + x`)
    //    0: aload_0; 1: iload_1; 2: bipush 10; 4: dup; 5: istore_1; 6: iadd; 7: iload_1; 8: iadd;
    //    9: iconst_1; 10: bastore (0x54 on int[]!); 11: return
    let bad_array_store = [
        0x2a, 0x1b, 0x10, 10, 0x59, 0x3c, 0x60, 0x1b, 0x60, 0x04, 0x54, 0xb1,
    ];
    let report = recover_single_method_class(b"([II)V", 5, 2, &bad_array_store);
    assert!(
        report.text.contains("@bytecode") && !report.text.contains("saved0"),
        "mismatched bastore on int[] must refuse with ZERO dead saved0:\n{}",
        report.text
    );

    // 5a. `iaload` stored directly into `byte` local (`([IB)I`: `b; b = intArr[0]; return old_b + b;`)
    //    0: iload_1; 1: aload_0; 2: iconst_0; 3: iaload; 4: istore_1; 5: iload_1; 6: iadd; 7: ireturn
    let iaload_into_byte = [0x1b, 0x2a, 0x03, 0x2e, 0x3c, 0x1b, 0x60, 0xac];
    let report = recover_single_method_class(b"([IB)I", 4, 2, &iaload_into_byte);
    assert!(
        report.text.contains("@bytecode") && !report.text.contains("saved0"),
        "iaload stored into byte local without i2b must refuse with ZERO dead saved0:\n{}",
        report.text
    );

    // 5b. `iaload` stored directly into `boolean` local (`([IZ)Z`: `z; z = intArr[0]; return old_z | z;`)
    let iaload_into_bool = [0x1b, 0x2a, 0x03, 0x2e, 0x3c, 0x1b, 0x80, 0xac];
    let report = recover_single_method_class(b"([IZ)Z", 4, 2, &iaload_into_bool);
    assert!(
        report.text.contains("@bytecode") && !report.text.contains("saved0"),
        "iaload stored into boolean local must refuse with ZERO dead saved0:\n{}",
        report.text
    );
}

#[test]
fn indirect_snapshot_forward_conditional_carry_negative_refuses_without_dead_saved() {
    // `takesIntBool((x + 1) + (x = 10), <iconst_2 into boolean>) + (flag ? 1 : 2)`
    // `takesIntBool` is a `forward_conditional_carries` root (not a statement): its invalid
    // second argument (`iconst_2` for `Z`) MUST be rejected by the trial render without leaving
    // any dead `saved` declaration behind.
    let code = [
        0x1a, 0x04, 0x60, // 0..2: x + 1
        0x10, 10, 0x59, 0x3b, // 3..6: dup; x = 10
        0x60, // 7: (x + 1) + 10
        0x05, // 8: iconst_2 (invalid boolean argument!)
        0xb8, 0x00, 0x15, // 9..11: invokestatic #21 Test.takesIntBool(IZ)I
        0x1b, // 12: iload_1 (flag)
        0x99, 0x00, 0x07, // 13..15: ifeq -> 20
        0x04, // 16: iconst_1
        0xa7, 0x00, 0x04, // 17..19: goto -> 21
        0x05, // 20: iconst_2
        0x60, // 21: iadd
        0xac, // 22: ireturn
    ];
    let bytes = build_snapshot_counterexample_class(b"(IZ)I", 4, 2, &code, b"java/lang/Object");
    let report = recover_custom_class(&bytes, "(IZ)I");
    assert!(
        report.text.contains("@bytecode"),
        "invalid forward_conditional_carries Invoke argument must be refused:\n{}",
        report.text
    );
    let code_lines: String = report
        .text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !code_lines.contains("saved") && !report.text.contains("saved0"),
        "refused forward_conditional_carries consumer must leave ZERO dead `saved` declarations:\n{}",
        report.text
    );
}

#[test]
fn indirect_snapshot_forward_conditional_carry_positive_control_recovers_cleanly() {
    // Positive control: `takesIntBool((x + 1) + (x = 10), flag) + (flag ? 1 : 2)`
    let code = [
        0x1a, 0x04, 0x60, // 0..2: x + 1
        0x10, 10, 0x59, 0x3b, // 3..6: dup; x = 10
        0x60, // 7: (x + 1) + 10
        0x1b, // 8: iload_1 (valid boolean `flag`)
        0xb8, 0x00, 0x15, // 9..11: invokestatic #21 Test.takesIntBool(IZ)I
        0x1b, // 12: iload_1 (flag)
        0x99, 0x00, 0x07, // 13..15: ifeq -> 20
        0x04, // 16: iconst_1
        0xa7, 0x00, 0x04, // 17..19: goto -> 21
        0x05, // 20: iconst_2
        0x60, // 21: iadd
        0xac, // 22: ireturn
    ];
    let bytes = build_snapshot_counterexample_class(b"(IZ)I", 4, 2, &code, b"java/lang/Object");
    let report = recover_custom_class(&bytes, "(IZ)I");
    assert!(
        !report.text.contains("@bytecode"),
        "valid forward_conditional_carries Invoke with overwritten-local arg must recover cleanly:\n{}",
        report.text
    );
    assert!(
        report.text.contains("takesIntBool(") && report.text.contains("arg0 = 10;"),
        "expected recovered takesIntBool call and local overwrite:\n{}",
        report.text
    );
}
