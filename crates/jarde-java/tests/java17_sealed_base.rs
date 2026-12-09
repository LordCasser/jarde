//! Sealed-base evidence for Java 17, read through the ordinary reader path.
//!
//! `Base` and `Open` are the JV-C `sealed` oracle samples (javac 23.0.1 `--release 17 -g`,
//! `/tmp/jarde-jv-c-sealed`); `Nest$Inner` is a nested sealed class compiled the same way.

use jarde_java::StopReason;
use jarde_java::class_unit::channels::sealed_unit::{
    ProvedSealedBase, SealedBaseDecision, prove_prepared_sealed_base, prove_sealed_child,
};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::Budget;
use jarde_reader::classfile::{ClassFacts, CpEntryKind, class_facts};
use jarde_reader::model::JvmBytes;
use jarde_reader::prepared::PreparedClass;

const BASE: &[u8] = include_bytes!("fixtures/java17-sealed/Base.class");
const OPEN: &[u8] = include_bytes!("fixtures/java17-sealed/Open.class");
const NESTED: &[u8] = include_bytes!("fixtures/java17-sealed/Nest$Inner.class");
const COUNTER: &[u8] = include_bytes!("fixtures/java17-records/Counter.class");

fn budget() -> Budget {
    Budget::new(jarde_reader::budget::Limits {
        input_bytes: 1 << 20,
        archive_entries: 1 << 10,
        entry_bytes: 1 << 20,
        read_bytes: 1 << 20,
        class_bytes: 1 << 20,
        attribute_bytes: 1 << 20,
        class_headers: 1 << 10,
        method_bodies: 1 << 10,
        analysis_steps: 1 << 20,
        ir_items: 1 << 20,
        result_items: 1 << 20,
        code_bytes: 1 << 20,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    })
}

/// Opens the fixture as a one-class snapshot, prepares it the way a class task does, and proves
/// the sealed base over that same prepared class.
fn decide(bytes: &[u8], budget: &mut Budget) -> Result<SealedBaseDecision, StopReason> {
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes.to_vec()), budget)
        .expect("fixture opens as a snapshot");
    let read = snapshot
        .prepared_root_class(budget)
        .expect("fixture root class prepares");
    let prepared = PreparedClass::prepare(&read, budget).expect("member table reads");
    prove_prepared_sealed_base(&prepared, budget)
}

fn refused(decision: &SealedBaseDecision) -> &str {
    match decision {
        SealedBaseDecision::Refused(reason) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn javac_sealed_bases_are_proved_with_their_declaration_order() {
    let base = decide(BASE, &mut budget()).expect("no stop");
    let SealedBaseDecision::Proved(ProvedSealedBase {
        internal_name,
        simple_name,
        permitted,
        ..
    }) = &base
    else {
        panic!("{base:?}");
    };
    assert_eq!(internal_name, &JvmBytes::from_unicode("probe7/Base"));
    assert_eq!(simple_name, "Base");
    assert_eq!(
        permitted,
        &[
            JvmBytes::from_unicode("probe7/Alpha"),
            JvmBytes::from_unicode("probe7/Beta")
        ]
    );
    let open = decide(OPEN, &mut budget()).expect("no stop");
    assert!(matches!(
        &open,
        SealedBaseDecision::Proved(ProvedSealedBase { permitted, .. })
            if permitted == &[JvmBytes::from_unicode("probe7/Leaf")]
    ));
}

#[test]
fn a_class_without_the_attribute_is_not_sealed() {
    assert_eq!(
        decide(COUNTER, &mut budget()),
        Ok(SealedBaseDecision::NotSealed)
    );
}

#[test]
fn a_nested_sealed_class_is_refused_as_not_top_level() {
    let decision = decide(NESTED, &mut budget()).expect("no stop");
    assert!(refused(&decision).contains("nested"), "{decision:?}");
}

#[test]
fn an_illegal_class_file_version_for_the_attribute_is_refused_not_ignored() {
    // `PermittedSubclasses` is legal from 61; on 60 the reader forms no fact for the explicit
    // attribute, which is a refusal rather than "not sealed".
    let mut patched = BASE.to_vec();
    patched[6..8].copy_from_slice(&60u16.to_be_bytes());
    let decision = decide(&patched, &mut budget()).expect("no stop");
    assert_eq!(
        refused(&decision),
        "the PermittedSubclasses attribute is not legal for this class file"
    );
    // Java 21 (65.0) is a standard release supporting `PermittedSubclasses`.
    patched[6..8].copy_from_slice(&65u16.to_be_bytes());
    let decision = decide(&patched, &mut budget()).expect("no stop");
    assert!(
        matches!(decision, SealedBaseDecision::Proved(_)),
        "major 65.0 should be proved: {decision:?}"
    );
    // Preview bytecode (`minor == 65535`) is explicitly refused.
    patched[4..6].copy_from_slice(&65535u16.to_be_bytes());
    let decision = decide(&patched, &mut budget()).expect("no stop");
    assert_eq!(
        refused(&decision),
        "class file version is not a standard release >= 61.0"
    );
}

#[test]
fn budget_and_cancellation_are_stops() {
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(BASE.to_vec()), &mut budget())
        .expect("fixture opens");
    let mut cancelled = budget();
    let read = snapshot
        .prepared_root_class(&mut cancelled)
        .expect("prepares");
    let prepared = PreparedClass::prepare(&read, &mut cancelled).expect("reads");
    cancelled.cancellation_token().cancel();
    assert_eq!(
        prove_prepared_sealed_base(&prepared, &mut cancelled),
        Err(StopReason::Cancelled { at: None })
    );
    let mut exhausted = Budget::new(jarde_reader::budget::Limits {
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    });
    assert!(matches!(
        prove_prepared_sealed_base(&prepared, &mut exhausted),
        Err(StopReason::Budget { .. })
    ));
}

#[test]
fn a_permits_list_naming_one_class_twice_is_refused() {
    // The attribute's own content: a `u16` count, then one `CONSTANT_Class` index per entry.
    // The second entry is repointed to the first entry's class through the real pool, so the
    // list names one class twice; the original bytes stay proved.
    let mut budget = budget();
    let facts = class_facts(BASE, &mut budget).expect("fixture reads");
    let shell = facts
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0 == b"PermittedSubclasses")
        .expect("fixture carries the attribute");
    let start = usize::try_from(shell.content_span.start).unwrap();
    assert_eq!(BASE[start], 0, "the fixture lists fewer than 256 classes");
    assert_eq!(BASE[start + 1], 2, "the fixture lists exactly two classes");
    let first = u16::from_be_bytes([BASE[start + 2], BASE[start + 3]]);
    let CpEntryKind::Class { name, .. } = &facts
        .constant_pool
        .iter()
        .find(|entry| entry.index == first)
        .expect("the first entry is a pool index")
        .kind
    else {
        panic!("the first entry names a class");
    };
    assert_eq!(name.0, b"probe7/Alpha");

    let mut patched = BASE.to_vec();
    patched[start + 4..start + 6].copy_from_slice(&first.to_be_bytes());
    let decision = decide(&patched, &mut budget).expect("no stop");
    assert_eq!(refused(&decision), "the permits list names one class twice");
    patched[start + 4..start + 6].copy_from_slice(&BASE[start + 4..start + 6]);
    assert_eq!(patched, BASE);
    assert!(matches!(
        decide(BASE, &mut budget).expect("no stop"),
        SealedBaseDecision::Proved(_)
    ));
}

// ---- 1.2: the selected child's binding to a proved base ---------------------------------

const ALPHA: &[u8] = include_bytes!("fixtures/java17-sealed/Alpha.class");
const BETA: &[u8] = include_bytes!("fixtures/java17-sealed/Beta.class");
const LEAF: &[u8] = include_bytes!("fixtures/java17-sealed/Leaf.class");
const DEEP: &[u8] = include_bytes!("fixtures/java17-sealed/Deep.class");

fn base(budget: &mut Budget) -> ProvedSealedBase {
    let SealedBaseDecision::Proved(base) = decide(BASE, budget).expect("no stop") else {
        panic!("Base is a proved sealed base");
    };
    base
}

/// The selected child's declaration facts, read the way the same selection reads them.
fn child_facts(bytes: &[u8], budget: &mut Budget) -> ClassFacts {
    class_facts(bytes, budget).expect("child reads")
}

#[test]
fn direct_final_children_of_the_base_are_proved_by_their_permitted_name() {
    let mut budget = budget();
    let base = base(&mut budget);
    assert_eq!(base.permitted[0].0, b"probe7/Alpha");
    for (bytes, expected, name) in [
        (ALPHA, b"probe7/Alpha".as_slice(), "Alpha"),
        (BETA, b"probe7/Beta".as_slice(), "Beta"),
    ] {
        let child = child_facts(bytes, &mut budget);
        assert_eq!(
            prove_sealed_child(
                &base,
                &JvmBytes(expected.to_vec()),
                &child,
                bytes,
                &mut budget
            ),
            Ok(Some(name.to_owned()))
        );
    }
}

#[test]
fn a_child_selected_under_another_permitted_name_is_not_proved() {
    let mut budget = budget();
    let base = base(&mut budget);
    let alpha = child_facts(ALPHA, &mut budget);
    assert_eq!(
        prove_sealed_child(
            &base,
            &JvmBytes(b"probe7/Beta".to_vec()),
            &alpha,
            ALPHA,
            &mut budget
        ),
        Ok(None)
    );
    assert_eq!(
        prove_sealed_child(
            &base,
            &JvmBytes(b"probe7/Deep".to_vec()),
            &alpha,
            ALPHA,
            &mut budget
        ),
        Ok(None)
    );
}

#[test]
fn non_sealed_direct_child_is_proved_while_indirect_final_child_is_not() {
    let mut budget = budget();
    let open = match decide(OPEN, &mut budget).expect("no stop") {
        SealedBaseDecision::Proved(open) => open,
        other => panic!("Open is a proved sealed base, got {other:?}"),
    };
    // Leaf is Open's permitted direct `non-sealed` child.
    let leaf = child_facts(LEAF, &mut budget);
    assert_eq!(
        prove_sealed_child(
            &open,
            &JvmBytes(b"probe7/Leaf".to_vec()),
            &leaf,
            LEAF,
            &mut budget
        ),
        Ok(Some("Leaf".to_owned()))
    );
    // Deep is `public final` but extends Leaf, not the sealed base.
    let deep = child_facts(DEEP, &mut budget);
    assert_eq!(
        prove_sealed_child(
            &open,
            &JvmBytes(b"probe7/Deep".to_vec()),
            &deep,
            DEEP,
            &mut budget
        ),
        Ok(None)
    );
}

#[test]
fn child_proof_reports_budget_and_cancellation_as_stops() {
    let mut wide = budget();
    let base = base(&mut wide);
    let alpha = child_facts(ALPHA, &mut wide);
    let expected = JvmBytes(b"probe7/Alpha".to_vec());
    let mut cancelled = budget();
    cancelled.cancellation_token().cancel();
    assert_eq!(
        prove_sealed_child(&base, &expected, &alpha, ALPHA, &mut cancelled),
        Err(StopReason::Cancelled { at: None })
    );
    // The proof bills one analysis step before it compares anything.
    let mut exhausted = Budget::new(jarde_reader::budget::Limits {
        analysis_steps: 0,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    });
    assert!(matches!(
        prove_sealed_child(&base, &expected, &alpha, ALPHA, &mut exhausted),
        Err(StopReason::Budget { .. })
    ));
}
