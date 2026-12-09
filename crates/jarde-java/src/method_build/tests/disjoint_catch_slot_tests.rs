use super::*;
use jarde_reader::budget::{BudgetDimension, CancellationToken};

const CP_RUN: u16 = 13;
const CP_NO_SUCH_FIELD_ERROR: u16 = 15;
const CP_ILLEGAL_ARG_EX: u16 = 17;
const CP_ARITHMETIC_EX: u16 = 19;
const CP_RUNTIME_EX: u16 = 31;
const CP_EXCEPTION: u16 = 33;
const CP_IAE_GET_MESSAGE: u16 = 34;
const CP_AE_GET_MESSAGE: u16 = 35;
const CP_SINK: u16 = 29;

fn build_catch_class(
    desc: &[u8],
    max_stack: u16,
    max_locals: u16,
    code: &[u8],
    handlers: &[(u16, u16, u16, u16)],
) -> Vec<u8> {
    fn u16_be(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn utf8(out: &mut Vec<u8>, s: &[u8]) {
        out.push(1);
        u16_be(out, u16::try_from(s.len()).unwrap());
        out.extend_from_slice(s);
    }
    fn class(out: &mut Vec<u8>, name_idx: u16) {
        out.push(7);
        u16_be(out, name_idx);
    }
    fn nat(out: &mut Vec<u8>, name_idx: u16, desc_idx: u16) {
        out.push(12);
        u16_be(out, name_idx);
        u16_be(out, desc_idx);
    }
    fn methodref(out: &mut Vec<u8>, class_idx: u16, nat_idx: u16) {
        out.push(10);
        u16_be(out, class_idx);
        u16_be(out, nat_idx);
    }
    fn ifaceref(out: &mut Vec<u8>, class_idx: u16, nat_idx: u16) {
        out.push(11);
        u16_be(out, class_idx);
        u16_be(out, nat_idx);
    }

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0xcafebabe_u32.to_be_bytes());
    u16_be(&mut bytes, 0);
    u16_be(&mut bytes, 49); // Java 5: verifier requires no StackMapTable
    u16_be(&mut bytes, 36); // cp_count = 36 (indices 1..=35)

    utf8(&mut bytes, b"Test"); // 1
    class(&mut bytes, 1); // 2
    utf8(&mut bytes, b"java/lang/Object"); // 3
    class(&mut bytes, 3); // 4
    utf8(&mut bytes, b"method"); // 5
    utf8(&mut bytes, desc); // 6
    utf8(&mut bytes, b"Code"); // 7
    utf8(&mut bytes, b"java/lang/Runnable"); // 8
    class(&mut bytes, 8); // 9
    utf8(&mut bytes, b"run"); // 10
    utf8(&mut bytes, b"()V"); // 11
    nat(&mut bytes, 10, 11); // 12
    ifaceref(&mut bytes, 9, 12); // 13: Runnable.run()V
    utf8(&mut bytes, b"java/lang/NoSuchFieldError"); // 14
    class(&mut bytes, 14); // 15
    utf8(&mut bytes, b"java/lang/IllegalArgumentException"); // 16
    class(&mut bytes, 16); // 17
    utf8(&mut bytes, b"java/lang/ArithmeticException"); // 18
    class(&mut bytes, 18); // 19
    utf8(&mut bytes, b"java/lang/Throwable"); // 20
    class(&mut bytes, 20); // 21
    utf8(&mut bytes, b"getMessage"); // 22
    utf8(&mut bytes, b"()Ljava/lang/String;"); // 23
    nat(&mut bytes, 22, 23); // 24
    methodref(&mut bytes, 21, 24); // 25: Throwable.getMessage()String
    utf8(&mut bytes, b"sink"); // 26
    utf8(&mut bytes, b"(Ljava/lang/String;)V"); // 27
    nat(&mut bytes, 26, 27); // 28
    methodref(&mut bytes, 2, 28); // 29: Test.sink(String)V
    utf8(&mut bytes, b"java/lang/RuntimeException"); // 30
    class(&mut bytes, 30); // 31
    utf8(&mut bytes, b"java/lang/Exception"); // 32
    class(&mut bytes, 32); // 33
    methodref(&mut bytes, 17, 24); // 34: IllegalArgumentException.getMessage()String
    methodref(&mut bytes, 19, 24); // 35: ArithmeticException.getMessage()String

    u16_be(&mut bytes, 0x0021); // public super
    u16_be(&mut bytes, 2); // this_class
    u16_be(&mut bytes, 4); // super_class
    u16_be(&mut bytes, 0); // interfaces
    u16_be(&mut bytes, 0); // fields
    u16_be(&mut bytes, 1); // methods

    u16_be(&mut bytes, 0x0009); // public static
    u16_be(&mut bytes, 5); // name: method
    u16_be(&mut bytes, 6); // desc
    u16_be(&mut bytes, 1); // attributes: Code

    let mut content = Vec::new();
    u16_be(&mut content, max_stack);
    u16_be(&mut content, max_locals);
    content.extend_from_slice(&u32::try_from(code.len()).unwrap().to_be_bytes());
    content.extend_from_slice(code);
    u16_be(&mut content, u16::try_from(handlers.len()).unwrap());
    for &(start, end, handler, catch_type) in handlers {
        u16_be(&mut content, start);
        u16_be(&mut content, end);
        u16_be(&mut content, handler);
        u16_be(&mut content, catch_type);
    }
    u16_be(&mut content, 0); // Code attributes

    u16_be(&mut bytes, 7); // Code name
    bytes.extend_from_slice(&u32::try_from(content.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(&content);
    u16_be(&mut bytes, 0); // class attributes
    bytes
}

fn push_invokeinterface(code: &mut Vec<u8>, cp: u16, count: u8) {
    code.push(0xb9);
    code.extend_from_slice(&cp.to_be_bytes());
    code.push(count);
    code.push(0);
}

fn push_invokevirtual(code: &mut Vec<u8>, cp: u16) {
    code.push(0xb6);
    code.extend_from_slice(&cp.to_be_bytes());
}

fn push_invokestatic(code: &mut Vec<u8>, cp: u16) {
    code.push(0xb8);
    code.extend_from_slice(&cp.to_be_bytes());
}

fn push_goto(code: &mut Vec<u8>, offset: i16) {
    code.push(0xa7);
    code.extend_from_slice(&offset.to_be_bytes());
}

fn recover_catch_fixture(
    bytes: &[u8],
    desc: &str,
) -> (IteratorTestContext, crate::report::RecoveryReport, String) {
    let context = iterator_test_context(bytes, "method", desc, 8);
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
    let report = crate::report::recover(&request, &mut budget);
    assert!(report.produced(), "{:?}", report.stop());
    let text = report.text.clone();
    (context, report, text)
}

#[test]
fn two_and_three_sequential_empty_catches_reuse_slot_without_hoisting() {
    for count in [2usize, 3usize] {
        let mut code = Vec::new();
        let mut handlers = Vec::new();
        for _ in 0..count {
            let start = u16::try_from(code.len()).unwrap();
            code.push(0x2a); // aload_0
            push_invokeinterface(&mut code, CP_RUN, 1);
            let end = u16::try_from(code.len()).unwrap();
            push_goto(&mut code, 4); // jump past 3-byte goto + 1-byte astore_1
            let handler = u16::try_from(code.len()).unwrap();
            code.push(0x4c); // astore_1
            handlers.push((start, end, handler, CP_NO_SUCH_FIELD_ERROR));
        }
        code.push(0xb1); // return

        let bytes = build_catch_class(b"(Ljava/lang/Runnable;)V", 1, 2, &code, &handlers);
        let (context, report, text) = recover_catch_fixture(&bytes, "(Ljava/lang/Runnable;)V");
        assert!(
            context.declarations.incomplete.is_empty(),
            "count={count} incomplete={:?}\n{text}",
            context.declarations.incomplete
        );
        assert!(
            !context
                .declarations
                .placements
                .contains_key(&LocalVariable::whole(1)),
            "count={count} catch slot must not be hoisted or placed in method scope"
        );
        assert!(
            context.declarations.at_region.is_empty(),
            "count={count} must not hoist catch slot declaration"
        );
        assert!(
            report.fallbacks.is_empty() && !text.contains("@bytecode"),
            "count={count} fallbacks={:?}\n{text}",
            report.fallbacks
        );
        assert_eq!(
            text.matches("catch (java.lang.NoSuchFieldError local1)")
                .count(),
            count,
            "count={count}\n{text}"
        );
    }
}

#[test]
fn sequential_catches_reading_own_parameter_support_same_and_distinct_exception_types() {
    for (ex2, get_msg2, ex2_name) in [
        (
            CP_ILLEGAL_ARG_EX,
            CP_IAE_GET_MESSAGE,
            "java.lang.IllegalArgumentException",
        ),
        (
            CP_ARITHMETIC_EX,
            CP_AE_GET_MESSAGE,
            "java.lang.ArithmeticException",
        ),
    ] {
        let mut code = Vec::new();
        let mut handlers = Vec::new();
        for (catch_type, get_msg) in [(CP_ILLEGAL_ARG_EX, CP_IAE_GET_MESSAGE), (ex2, get_msg2)] {
            let start = u16::try_from(code.len()).unwrap();
            code.push(0x2a); // aload_0
            push_invokeinterface(&mut code, CP_RUN, 1);
            let end = u16::try_from(code.len()).unwrap();
            // skip 3 (goto) + 1 (astore_1) + 1 (aload_1) + 3 (invokevirtual) + 3 (invokestatic) = 11
            push_goto(&mut code, 11);
            let handler = u16::try_from(code.len()).unwrap();
            code.push(0x4c); // astore_1
            code.push(0x2b); // aload_1
            push_invokevirtual(&mut code, get_msg);
            push_invokestatic(&mut code, CP_SINK);
            handlers.push((start, end, handler, catch_type));
        }
        code.push(0xb1); // return

        let bytes = build_catch_class(b"(Ljava/lang/Runnable;)V", 1, 2, &code, &handlers);
        let (context, report, text) = recover_catch_fixture(&bytes, "(Ljava/lang/Runnable;)V");
        assert!(
            context.declarations.incomplete.is_empty(),
            "ex2={ex2_name} incomplete={:?}\n{text}",
            context.declarations.incomplete
        );
        assert!(
            !context
                .declarations
                .placements
                .contains_key(&LocalVariable::whole(1)),
            "ex2={ex2_name} catch slot must stay scoped to each catch header"
        );
        assert!(
            report.fallbacks.is_empty() && !text.contains("@bytecode"),
            "ex2={ex2_name} fallbacks={:?}\n{text}",
            report.fallbacks
        );
        assert!(
            text.contains("catch (java.lang.IllegalArgumentException local1)"),
            "{text}"
        );
        assert!(
            text.contains(&format!("catch ({ex2_name} local1)")),
            "{text}"
        );
        assert_eq!(text.matches("local1.getMessage()").count(), 2, "{text}");
    }
}

#[test]
fn catch_parameter_read_after_try_catch_stays_refused() {
    let mut code = Vec::new();
    code.push(0x01); // aconst_null
    code.push(0x4c); // astore_1
    let start = u16::try_from(code.len()).unwrap();
    code.push(0x2a); // aload_0
    push_invokeinterface(&mut code, CP_RUN, 1);
    let end = u16::try_from(code.len()).unwrap();
    push_goto(&mut code, 4); // past goto + astore_1
    let handler = u16::try_from(code.len()).unwrap();
    code.push(0x4c); // astore_1
    code.push(0x2b); // aload_1 (reads caught exception outside catch!)
    code.push(0xb0); // areturn

    let bytes = build_catch_class(
        b"(Ljava/lang/Runnable;)Ljava/lang/Throwable;",
        1,
        2,
        &code,
        &[(start, end, handler, CP_ILLEGAL_ARG_EX)],
    );
    let (context, report, text) =
        recover_catch_fixture(&bytes, "(Ljava/lang/Runnable;)Ljava/lang/Throwable;");
    assert!(
        matches!(
            context
                .declarations
                .placements
                .get(&LocalVariable::whole(1)),
            Some(DeclarationPlacement::Incomplete { .. })
        ),
        "escaping catch parameter must remain Incomplete: {:?}",
        context.declarations.placements
    );
    let _ = report;
    assert!(text.contains("@bytecode"), "{text}");
    assert!(text.contains("escapes catch parameter scope"), "{text}");
}

#[test]
fn nested_catch_clauses_reusing_same_slot_are_refused_per_jls64() {
    // try { arg0.run(); } catch (RuntimeException local1) {
    //     try { arg0.run(); } catch (Exception local1) {}
    // }
    let mut code = Vec::new();
    let outer_start = u16::try_from(code.len()).unwrap();
    code.push(0x2a); // 0: aload_0
    push_invokeinterface(&mut code, CP_RUN, 1); // 1..6
    let outer_end = u16::try_from(code.len()).unwrap(); // 6
    push_goto(&mut code, 14); // 6..9 -> jump to 20 (return)
    let outer_handler = u16::try_from(code.len()).unwrap(); // 9
    code.push(0x4c); // 9: astore_1 (outer catch)
    let inner_start = u16::try_from(code.len()).unwrap(); // 10
    code.push(0x2a); // 10: aload_0
    push_invokeinterface(&mut code, CP_RUN, 1); // 11..16
    let inner_end = u16::try_from(code.len()).unwrap(); // 16
    push_goto(&mut code, 4); // 16..19 -> jump to 20 (return)
    let inner_handler = u16::try_from(code.len()).unwrap(); // 19
    code.push(0x4c); // 19: astore_1 (inner catch — JLS §6.4 shadowing!)
    code.push(0xb1); // 20: return
    assert_eq!(code.len(), 21);

    let bytes = build_catch_class(
        b"(Ljava/lang/Runnable;)V",
        1,
        2,
        &code,
        &[
            (inner_start, inner_end, inner_handler, CP_EXCEPTION),
            (outer_start, outer_end, outer_handler, CP_RUNTIME_EX),
        ],
    );
    let (context, report, text) = recover_catch_fixture(&bytes, "(Ljava/lang/Runnable;)V");
    assert!(
        matches!(
            context
                .declarations
                .placements
                .get(&LocalVariable::whole(1)),
            Some(DeclarationPlacement::Incomplete { .. })
        ),
        "nested catch reusing same slot MUST be Incomplete: placements={:?}, incomplete={:?}\n{text}",
        context.declarations.placements,
        context.declarations.incomplete
    );
    let _ = report;
    assert!(text.contains("@bytecode"), "{text}");
    assert!(
        text.contains("nested catch parameters"),
        "expected nested catch refusal diagnostic:\n{text}"
    );
}

#[test]
fn forged_cross_catch_phi_read_in_second_catch_is_refused() {
    // Build a valid 2-sequential-catch fixture where catch 2 reads local1, then inject a forged
    // read in catch 2 that resolves to catch 1's write (and verify via both direct SSA write and
    // Phi-backed read) so prove_disjoint_catch_slot_reuse MUST refuse cross-clause value flow.
    let mut code = Vec::new();
    let mut handlers = Vec::new();
    for catch_type in [CP_ILLEGAL_ARG_EX, CP_ARITHMETIC_EX] {
        let start = u16::try_from(code.len()).unwrap();
        code.push(0x2a); // aload_0
        push_invokeinterface(&mut code, CP_RUN, 1);
        let end = u16::try_from(code.len()).unwrap();
        push_goto(&mut code, 11);
        let handler = u16::try_from(code.len()).unwrap();
        code.push(0x4c); // astore_1
        code.push(0x2b); // aload_1
        push_invokevirtual(&mut code, 25); // Throwable.getMessage
        push_invokestatic(&mut code, CP_SINK);
        handlers.push((start, end, handler, catch_type));
    }
    code.push(0xb1); // return

    let bytes = build_catch_class(b"(Ljava/lang/Runnable;)V", 1, 2, &code, &handlers);
    let context = iterator_test_context(&bytes, "method", "(Ljava/lang/Runnable;)V", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let code_facts = ir.code().unwrap();
    let operations = Operations::of(code_facts, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let uses = slot_uses(ssa, &operations, &context.reuse, &paths, &BTreeSet::new());
    let var = LocalVariable::whole(1);
    let base_uses = uses.get(&var).expect("slot 1 uses").clone();

    // Baseline is Disjoint.
    let mut budget = child_array_test_budget();
    assert!(matches!(
        prove_disjoint_catch_slot_reuse(
            var,
            &base_uses,
            &paths,
            ssa,
            &context.names,
            &context.reuse,
            &mut budget,
        ),
        Ok(DisjointCatchSlotReuse::Disjoint)
    ));

    // Forge catch 2's read to consume catch 1's entry write (cross-clause leak).
    let catch1_write = base_uses
        .iter()
        .find_map(|u| (u.bci == u32::from(handlers[0].2)).then_some(u.written)?)
        .expect("catch 1 entry write");
    let mut forged_uses = base_uses.clone();
    let catch2_read = forged_uses
        .iter_mut()
        .find(|u| u.read.is_some() && u.bci > u32::from(handlers[1].2))
        .expect("catch 2 read");
    catch2_read.read = Some(catch1_write);
    let mut budget = child_array_test_budget();
    assert!(
        matches!(
            prove_disjoint_catch_slot_reuse(
                var,
                &forged_uses,
                &paths,
                ssa,
                &context.names,
                &context.reuse,
                &mut budget,
            ),
            Ok(DisjointCatchSlotReuse::Refused { .. })
        ),
        "read in catch 2 reaching write in catch 1 MUST be refused"
    );

    // Also forge a Phi in SSA (using a real class with a Phi on local 1 merging catch 1 and
    // catch 2) and prove that a read of that Phi inside catch 2 is refused.
    let mut phi_code = Vec::new();
    // 0: aconst_null; 1: astore_1
    phi_code.push(0x01);
    phi_code.push(0x4c);
    let s1 = u16::try_from(phi_code.len()).unwrap();
    phi_code.push(0x2a); // aload_0
    push_invokeinterface(&mut phi_code, CP_RUN, 1);
    let e1 = u16::try_from(phi_code.len()).unwrap();
    push_goto(&mut phi_code, 4);
    let h1 = u16::try_from(phi_code.len()).unwrap();
    phi_code.push(0x4c); // astore_1 (catch 1)
    let s2 = u16::try_from(phi_code.len()).unwrap();
    phi_code.push(0x2a); // aload_0
    push_invokeinterface(&mut phi_code, CP_RUN, 1);
    let e2 = u16::try_from(phi_code.len()).unwrap();
    push_goto(&mut phi_code, 8); // skip goto(3) + aload_1(1) + invokevirtual(3) + invokestatic(3) -> wait: handler2 starts at astore_1? No, handler2 skips astore_1? Can't skip pop.
    // Instead, pop caught exception in catch 2 and read local 1 (Phi(null, catch1)):
    let h2 = u16::try_from(phi_code.len()).unwrap();
    phi_code.push(0x57); // pop
    phi_code.push(0x2b); // aload_1 (reads Phi(null, catch1)!)
    push_invokevirtual(&mut phi_code, 25);
    push_invokestatic(&mut phi_code, CP_SINK);
    phi_code.push(0xb1); // return
    // Fix goto2 offset: from (e2) to (return bci = phi_code.len() - 1)
    let goto2_pos = usize::from(e2);
    let ret_pos = phi_code.len() - 1;
    let rel = i16::try_from(ret_pos - goto2_pos).unwrap().to_be_bytes();
    phi_code[goto2_pos + 1] = rel[0];
    phi_code[goto2_pos + 2] = rel[1];

    let phi_bytes = build_catch_class(
        b"(Ljava/lang/Runnable;)V",
        2,
        2,
        &phi_code,
        &[
            (s1, e1, h1, CP_ILLEGAL_ARG_EX),
            (s2, e2, h2, CP_ARITHMETIC_EX),
        ],
    );
    let (phi_ctx, phi_report, phi_text) =
        recover_catch_fixture(&phi_bytes, "(Ljava/lang/Runnable;)V");
    assert!(
        !phi_ctx.declarations.incomplete.is_empty()
            || !phi_report.fallbacks.is_empty()
            || phi_text.contains("@bytecode"),
        "forged cross-catch Phi read MUST be refused:\n{phi_text}"
    );

    // Budget exhaustion & cancellation propagation on prove_disjoint_catch_slot_reuse.
    let mut limits = child_array_test_budget().limits().clone();
    limits.analysis_steps = 0;
    let mut exhausted = Budget::new(limits);
    assert!(matches!(
        prove_disjoint_catch_slot_reuse(
            var,
            &base_uses,
            &paths,
            ssa,
            &context.names,
            &context.reuse,
            &mut exhausted,
        ),
        Err(StopReason::Budget {
            dimension: BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    let token = CancellationToken::new();
    token.cancel();
    let mut cancelled =
        Budget::with_cancellation_token(jarde_reader::budget::Limits::default(), token);
    assert!(matches!(
        prove_disjoint_catch_slot_reuse(
            var,
            &base_uses,
            &paths,
            ssa,
            &context.names,
            &context.reuse,
            &mut cancelled,
        ),
        Err(StopReason::Cancelled { .. })
    ));
}

#[test]
fn mixed_enclosing_scope_and_catch_slot_reuse_stays_refused() {
    // Enclosing write before try + two sequential catches reusing slot 1.
    let mut code = Vec::new();
    code.push(0x01); // 0: aconst_null
    code.push(0x4c); // 1: astore_1 (enclosing scope!)
    let mut handlers = Vec::new();
    for catch_type in [CP_ILLEGAL_ARG_EX, CP_ARITHMETIC_EX] {
        let start = u16::try_from(code.len()).unwrap();
        code.push(0x2a); // aload_0
        push_invokeinterface(&mut code, CP_RUN, 1);
        let end = u16::try_from(code.len()).unwrap();
        push_goto(&mut code, 4);
        let handler = u16::try_from(code.len()).unwrap();
        code.push(0x4c); // astore_1
        handlers.push((start, end, handler, catch_type));
    }
    code.push(0xb1); // return

    let bytes = build_catch_class(b"(Ljava/lang/Runnable;)V", 1, 2, &code, &handlers);
    let (context, report, text) = recover_catch_fixture(&bytes, "(Ljava/lang/Runnable;)V");
    assert!(
        matches!(
            context
                .declarations
                .placements
                .get(&LocalVariable::whole(1)),
            Some(DeclarationPlacement::Incomplete { .. })
        ),
        "mixed enclosing scope + catch parameter slot MUST be refused: placements={:?}\n{text}",
        context.declarations.placements
    );
    let _ = report;
    assert!(text.contains("@bytecode"), "{text}");
    assert!(text.contains("escapes catch parameter scope"), "{text}");
    assert!(
        !text.contains("catch (java.lang.IllegalArgumentException local1)"),
        "must not emit shadowed catch header:\n{text}"
    );
}

#[test]
fn nested_inline_guard_catch_sharing_slot_is_refused_per_jls64() {
    // Build a real 2-sequential-catch method reusing slot 1 so `prove_disjoint_catch_slot_reuse`
    // has real SSA, `RegionPaths`, and `SlotUse`s for two disjoint catch clauses `[0, 1]` and
    // `[1, 1]`. Then insert an inline guard catch sharing slot 1 nested inside the first catch
    // clause (`[0, 1, 0]`): JLS §6.4 shadowing MUST refuse disjoint reuse rather than silently
    // skipping the inline guard catch.
    let mut code = Vec::new();
    let mut handlers = Vec::new();
    for catch_type in [CP_NO_SUCH_FIELD_ERROR, CP_ILLEGAL_ARG_EX] {
        let start = u16::try_from(code.len()).unwrap();
        code.push(0x2a); // aload_0
        push_invokeinterface(&mut code, CP_RUN, 1);
        let end = u16::try_from(code.len()).unwrap();
        push_goto(&mut code, 4);
        let handler = u16::try_from(code.len()).unwrap();
        code.push(0x4c); // astore_1
        handlers.push((start, end, handler, catch_type));
    }
    code.push(0xb1); // return

    let bytes = build_catch_class(b"(Ljava/lang/Runnable;)V", 1, 2, &code, &handlers);
    let context = iterator_test_context(&bytes, "method", "(Ljava/lang/Runnable;)V", 8);
    let ir = context.analysis.ir();
    let ssa = ir.ssa().unwrap();
    let code_facts = ir.code().unwrap();
    let operations = Operations::of(code_facts, ir.constant_pool());
    let mut paths = region_paths(&context.regions);
    let all_uses = slot_uses(ssa, &operations, &context.reuse, &paths, &BTreeSet::new());
    let var = LocalVariable::whole(1);
    let uses = all_uses.get(&var).expect("slot 1 uses").clone();
    assert_eq!(uses.len(), 2, "expected two handler entry stores on slot 1");

    let first_catch_path = paths
        .catch_parameters
        .iter()
        .find_map(|(path, (slot, handler))| {
            (*slot == 1 && !paths.inline_guard_catches.contains(path))
                .then(|| (path.clone(), handler.clone()))
        })
        .expect("at least one matched catch clause on slot 1");

    // Baseline without the nested inline guard catch proves Disjoint.
    let mut budget = child_array_test_budget();
    assert!(matches!(
        prove_disjoint_catch_slot_reuse(
            var,
            &uses,
            &paths,
            ssa,
            &context.names,
            &context.reuse,
            &mut budget,
        ),
        Ok(DisjointCatchSlotReuse::Disjoint)
    ));

    // Insert an inline guard catch nested inside the first catch clause sharing slot 1.
    let mut nested_inline_path = first_catch_path.0.clone();
    nested_inline_path.push(0);
    paths
        .catch_parameters
        .insert(nested_inline_path.clone(), (1, first_catch_path.1.clone()));
    paths.inline_guard_catches.insert(nested_inline_path);

    let mut budget = child_array_test_budget();
    assert!(
        matches!(
            prove_disjoint_catch_slot_reuse(
                var,
                &uses,
                &paths,
                ssa,
                &context.names,
                &context.reuse,
                &mut budget,
            ),
            Ok(DisjointCatchSlotReuse::Refused { .. })
        ),
        "inline guard catch nested inside a matched catch clause on the same slot must be refused per JLS §6.4"
    );
}
