use super::*;

const MULTI_RETURN_LOOP_TEST5: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test5-multi-return/TestTryCatchFinally5$TestCls.class"
);
const LOCAL_SOURCE_BOUNDARIES: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/recovered-inputs/changes/recover-proved-local-source-types/results/boundary-preflight-root-v1/javac23-debug/classes/LocalSourceTypesBoundaries.class"
);

const TEST5_DESCRIPTOR: &str = "(Ljadx/tests/integration/trycatch/TestTryCatchFinally5$TestCls$A;Ljadx/tests/integration/trycatch/TestTryCatchFinally5$TestCls$B;)Ljava/util/List;";

/// The multi-return loop finally reuses one slot for two lifetimes: a pending
/// `null` return save the frames cannot name, then the constructed list the
/// loop mutates. The declaration decision reads only the writes' own proven
/// value types — the frames' named constructor conversion — and converges on
/// the constructed class. No slot number, instruction offset or return-type
/// name takes part: the method's `List` return never becomes the declaration.
#[test]
fn multi_return_null_lead_local_declares_the_writes_common_proven_type() {
    let context = iterator_test_context(MULTI_RETURN_LOOP_TEST5, "test", TEST5_DESCRIPTOR, 8);
    let list_local = context
        .reuse
        .variable_at(5, 32)
        .expect("the pending-null store names the reused slot-5 local");
    assert_eq!(
        context.declarations.decided.get(&list_local),
        Some(&Decided::Type(Type::Reference(
            "java.util.ArrayList".to_owned()
        ))),
        "{:?}",
        context.declarations.decided
    );
}

/// A null first write followed by two writes whose proven types disagree
/// (`String`, then `StringBuilder`) states no common reference type. The
/// decision falls back to the frames' erasure spelling instead of fabricating
/// either write's type as the declaration.
#[test]
fn non_convergent_null_lead_writes_erase_instead_of_fabricating_a_common_type() {
    let context = iterator_test_context(LOCAL_SOURCE_BOUNDARIES, "mixedReferenceWrites", "(Z)V", 8);
    let mixed_local = context
        .reuse
        .variable_at(1, 1)
        .expect("the pending-null store names the reused slot-1 local");
    assert_eq!(
        context.declarations.decided.get(&mixed_local),
        Some(&Decided::Type(Type::Reference(
            "java.lang.Object".to_owned()
        ))),
        "{:?}",
        context.declarations.decided
    );
}
