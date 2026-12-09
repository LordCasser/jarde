//! Canonical-constructor evidence for Java 17 records, read through the ordinary reader path.
//!
//! `Counter` is javac's default canonical constructor and must be proved; `Tick` carries a compact
//! constructor side effect and must be refused. The two counterexamples are derived in memory from
//! the decoded instruction facts, never from stored patched classes or fixed BCI/CP numbers.

use jarde_java::ACC_PUBLIC;
use jarde_java::StopReason;
use jarde_java::Type;
use jarde_java::class_unit::channels::record_unit::{
    RecordCanonicalConstructor, RecordComponentMemberSlots, RecordConstructorVisibility,
    RecordNesting, RecordObjectMethodSlots, RecordProjectionDecision, prove_canonical_constructor,
    prove_prepared_record, prove_record_component_members, prove_record_object_methods,
};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::Budget;
use jarde_reader::classfile::{
    BootstrapMethodFacts, ClassFacts, CpEntryKind, InstructionOperands, MemberHeader,
    MethodCodeFacts, OutputLevel, bootstrap_methods, class_facts, cp_entry, method_code_facts,
};
use jarde_reader::model::{ExecutionReport, JvmBytes, JvmString};
use jarde_reader::modern::{RecordComponentFacts, modern_facts};
use jarde_reader::prepared::PreparedClass;

const COUNTER: &[u8] = include_bytes!("fixtures/java17-records/Counter.class");
const TICK: &[u8] = include_bytes!("fixtures/java17-records/Tick.class");

fn budget() -> Budget {
    Budget::new(jarde_reader::budget::Limits {
        class_bytes: 1 << 20,
        attribute_bytes: 1 << 20,
        code_bytes: 1 << 20,
        result_items: 1 << 20,
        ir_items: 1 << 20,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    })
}

/// Everything one class states that the proof consumes: header members, `Record` components,
/// the canonical constructor's body and the constant pool, from one `class_facts` read.
struct Evidence {
    class: ClassFacts,
    components: Vec<RecordComponentFacts>,
    constructor: MemberHeader,
    code: MethodCodeFacts,
}

fn read(bytes: &[u8]) -> Evidence {
    let mut budget = budget();
    let class = class_facts(bytes, &mut budget).expect("fixture class reads");
    let modern =
        modern_facts(bytes, &class, OutputLevel::Java8, &mut budget).expect("modern facts");
    let components = modern
        .record
        .expect("fixture carries a Record attribute")
        .components;
    let constructor = class
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>")
        .expect("fixture carries a canonical constructor")
        .clone();
    let code = method_code_facts(bytes, &constructor, &mut budget).expect("constructor code reads");
    assert!(matches!(code.execution, ExecutionReport::Complete { .. }));
    Evidence {
        class,
        components,
        constructor,
        code,
    }
}

fn prove(evidence: &Evidence) -> Result<bool, StopReason> {
    prove_canonical_constructor(
        &JvmBytes(evidence.class.this_class.raw().0.clone()),
        evidence.class.access_flags & ACC_PUBLIC,
        &evidence.components,
        &evidence.constructor,
        &evidence.code,
        &evidence.class.constant_pool,
        &mut budget(),
    )
}

/// Class-file byte offset of one instruction and its typed operands.
fn instruction(evidence: &Evidence, position: usize) -> (u64, &InstructionOperands) {
    let fact = &evidence.code.instructions[position];
    (
        evidence.code.code_span.start + u64::from(fact.bci),
        &evidence.code.operands()[position],
    )
}

/// The `Fieldref` pool index of the `putfield` that writes the component with `descriptor`, and
/// the class-file offsets of that write and of the load that feeds it — all located through the
/// pool, never from a fixed offset.
fn field_write_site(evidence: &Evidence, descriptor: &[u8]) -> (u64, u64, u16) {
    let position = evidence
        .code
        .operands()
        .iter()
        .position(|operands| {
            matches!(
                &cp_entry(&evidence.class.constant_pool, operands.constant_pool_index.unwrap_or(0))
                    .ok()
                    .map(|entry| &entry.kind),
                Some(CpEntryKind::FieldRef { descriptor: field, .. }) if field.0 == descriptor
            )
        })
        .expect("fixture writes that component");
    let (write, write_operands) = instruction(evidence, position);
    let (load, _) = instruction(evidence, position - 1);
    (load, write, write_operands.constant_pool_index.unwrap())
}

/// The pool index of the `Fieldref` with the given name and descriptor.
fn field_ref_index(evidence: &Evidence, name: &[u8], descriptor: &[u8]) -> u16 {
    evidence
        .class
        .constant_pool
        .iter()
        .find_map(|entry| {
            matches!(
                &entry.kind,
                CpEntryKind::FieldRef { name: n, descriptor: d, .. }
                    if n.0 == name && d.0 == descriptor
            )
            .then_some(entry.index)
        })
        .expect("fixture declares that field")
}

#[test]
fn javac_default_canonical_constructor_is_proved() {
    let evidence = read(COUNTER);
    let components: Vec<_> = evidence
        .components
        .iter()
        .map(|component| {
            (
                component.name.to_unicode().unwrap().to_string(),
                component.descriptor.to_unicode().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        components,
        vec![
            ("count".to_string(), "I".to_string()),
            ("elapsed".to_string(), "J".to_string())
        ]
    );
    assert_eq!(evidence.constructor.descriptor.raw().0, b"(IJ)V");
    // The real body uses the short forms: `lload_2` reads slot 2, the first of the two `long`
    // slots, and the reader states that slot in the typed operand the proof consumes.
    let (load, _, _) = field_write_site(&evidence, b"J");
    let elapsed_load_position = evidence
        .code
        .instructions
        .iter()
        .position(|fact| evidence.code.code_span.start + u64::from(fact.bci) == load)
        .unwrap();
    assert_eq!(
        evidence.code.operands()[elapsed_load_position]
            .local
            .map(|local| local.index),
        Some(2)
    );
    assert_eq!(prove(&evidence), Ok(true));
}

#[test]
fn compact_constructor_side_effect_is_refused() {
    let evidence = read(TICK);
    // Same component shape as Counter; only the body differs.
    assert_eq!(evidence.constructor.descriptor.raw().0, b"(IJ)V");
    assert_eq!(evidence.components.len(), 2);
    assert_eq!(prove(&evidence), Ok(false));
}

#[test]
fn long_parameter_loaded_from_its_second_slot_is_refused() {
    let evidence = read(COUNTER);
    let (load, _, _) = field_write_site(&evidence, b"J");
    let mut patched = COUNTER.to_vec();
    assert_eq!(patched[load as usize], 0x20, "fixture encodes lload_2");
    patched[load as usize] = 0x21; // lload_3: the second half of the `long`, still a valid load.
    let mutated = read(&patched);
    assert_eq!(prove(&mutated), Ok(false));
}

#[test]
fn write_through_another_components_fieldref_is_refused() {
    let evidence = read(COUNTER);
    let (_, write, original) = field_write_site(&evidence, b"J");
    let other = field_ref_index(&evidence, b"count", b"I");
    assert_ne!(original, other);
    let mut patched = COUNTER.to_vec();
    patched[write as usize + 1..write as usize + 3].copy_from_slice(&other.to_be_bytes());
    let mutated = read(&patched);
    assert_eq!(prove(&mutated), Ok(false));
    // The mutation is the only difference: the same bytes with the original index are proved.
    patched[write as usize + 1..write as usize + 3].copy_from_slice(&original.to_be_bytes());
    assert_eq!(patched, COUNTER);
}

#[test]
fn constructor_header_must_match_the_components() {
    let evidence = read(COUNTER);
    let mut wrong = evidence.constructor.clone();
    wrong.descriptor = JvmString::from_unicode("(JJ)V");
    let owner = JvmBytes(evidence.class.this_class.raw().0.clone());
    assert_eq!(
        prove_canonical_constructor(
            &owner,
            ACC_PUBLIC,
            &evidence.components,
            &wrong,
            &evidence.code,
            &evidence.class.constant_pool,
            &mut budget()
        ),
        Ok(false)
    );
    // `public` is the whole flag word javac gives the canonical constructor; one more
    // observable bit is not the generated constructor.
    let mut extra = evidence.constructor.clone();
    extra.access_flags |= 0x0020;
    assert_eq!(
        prove_canonical_constructor(
            &owner,
            ACC_PUBLIC,
            &evidence.components,
            &extra,
            &evidence.code,
            &evidence.class.constant_pool,
            &mut budget()
        ),
        Ok(false)
    );
}

#[test]
fn cancellation_is_a_stop_not_a_refusal() {
    let evidence = read(COUNTER);
    let mut budget = budget();
    budget.cancellation_token().cancel();
    assert!(matches!(
        prove_canonical_constructor(
            &JvmBytes(evidence.class.this_class.raw().0.clone()),
            ACC_PUBLIC,
            &evidence.components,
            &evidence.constructor,
            &evidence.code,
            &evidence.class.constant_pool,
            &mut budget
        ),
        Err(StopReason::Cancelled { at: None })
    ));
}

#[test]
fn an_ir_item_bound_is_a_budget_stop() {
    let evidence = read(COUNTER);
    let mut budget = Budget::new(jarde_reader::budget::Limits {
        ir_items: 0,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    });
    match prove_canonical_constructor(
        &JvmBytes(evidence.class.this_class.raw().0.clone()),
        ACC_PUBLIC,
        &evidence.components,
        &evidence.constructor,
        &evidence.code,
        &evidence.class.constant_pool,
        &mut budget,
    ) {
        Err(StopReason::Budget { dimension, .. }) => {
            assert_eq!(dimension, jarde_reader::budget::BudgetDimension::IrItems)
        }
        other => panic!("expected a budget stop, got {other:?}"),
    }
}

// ---- JV-C 2.1: component / field / accessor correspondence -----------------------------

const TOCK: &[u8] = include_bytes!("fixtures/java17-records/Tock.class");

/// Every method's body keyed by its physical index, so the member proof borrows the real table.
fn bodies(bytes: &[u8], class: &ClassFacts) -> Vec<Option<MethodCodeFacts>> {
    let mut budget = budget();
    class
        .methods
        .iter()
        .map(|method| method_code_facts(bytes, method, &mut budget).ok())
        .collect()
}

fn member_slots(
    bytes: &[u8],
    class: &ClassFacts,
    components: &[RecordComponentFacts],
) -> Option<Vec<RecordComponentMemberSlots>> {
    let all = bodies(bytes, class);
    let table: Vec<Option<&MethodCodeFacts>> = all.iter().map(|body| body.as_ref()).collect();
    let owner = JvmBytes(class.this_class.raw().0.clone());
    prove_record_component_members(&owner, components, class, &table, &mut budget())
        .expect("no stop under the test budget")
}

#[test]
fn javac_default_components_pair_with_their_own_field_and_accessor() {
    for bytes in [COUNTER, TICK] {
        let evidence = read(bytes);
        let slots = member_slots(bytes, &evidence.class, &evidence.components)
            .expect("default record members are proved");
        assert_eq!(slots.len(), 2);
        for (component, slot) in evidence.components.iter().zip(&slots) {
            let field = &evidence.class.fields[slot.field_index as usize];
            let accessor = &evidence.class.methods[slot.accessor_index as usize];
            assert_eq!(field.name.raw().0, component.name.0);
            assert_eq!(field.descriptor.raw().0, component.descriptor.0);
            assert_eq!(field.access_flags, 0x0012);
            assert_eq!(accessor.name.raw().0, component.name.0);
            assert_eq!(
                accessor.descriptor.raw().0,
                [b"()", component.descriptor.0.as_slice()].concat()
            );
            assert_eq!(accessor.access_flags, 0x0001);
        }
        assert_ne!(slots[0].field_index, slots[1].field_index);
        assert_ne!(slots[0].accessor_index, slots[1].accessor_index);
    }
}

#[test]
fn accessor_side_effect_is_refused() {
    let evidence = read(TOCK);
    assert_eq!(evidence.components.len(), 2);
    assert_eq!(
        member_slots(TOCK, &evidence.class, &evidence.components),
        None
    );
}

#[test]
fn accessor_reading_another_components_fieldref_is_refused() {
    let evidence = read(COUNTER);
    let count = evidence
        .class
        .methods
        .iter()
        .position(|method| method.name.raw().0 == b"count" && method.descriptor.raw().0 == b"()I")
        .unwrap();
    let all = bodies(COUNTER, &evidence.class);
    let code = all[count].as_ref().unwrap();
    // `aload_0; getfield; ireturn`: the read is the second instruction, named through the pool.
    assert_eq!(code.instructions.len(), 3);
    let getfield = &code.instructions[1];
    let other = field_ref_index(&evidence, b"elapsed", b"J");
    let at = (code.code_span.start + u64::from(getfield.bci) + 1) as usize;
    let mut patched = COUNTER.to_vec();
    patched[at..at + 2].copy_from_slice(&other.to_be_bytes());
    let mutated = read(&patched);
    assert_eq!(
        member_slots(&patched, &mutated.class, &mutated.components),
        None
    );
    // The same bytes with the original index are proved: the Fieldref identity is the only cause.
    assert!(member_slots(COUNTER, &evidence.class, &evidence.components).is_some());
}

#[test]
fn an_accessor_without_a_read_body_is_not_proved() {
    let evidence = read(COUNTER);
    let table: Vec<Option<&MethodCodeFacts>> = vec![None; evidence.class.methods.len()];
    assert_eq!(
        prove_record_component_members(
            &JvmBytes(evidence.class.this_class.raw().0.clone()),
            &evidence.components,
            &evidence.class,
            &table,
            &mut budget()
        ),
        Ok(None)
    );
}

#[test]
fn member_proof_reports_budget_and_cancellation_as_stops() {
    let evidence = read(COUNTER);
    let all = bodies(COUNTER, &evidence.class);
    let table: Vec<Option<&MethodCodeFacts>> = all.iter().map(|body| body.as_ref()).collect();
    let owner = JvmBytes(evidence.class.this_class.raw().0.clone());
    let mut cancelled = budget();
    cancelled.cancellation_token().cancel();
    assert!(matches!(
        prove_record_component_members(
            &owner,
            &evidence.components,
            &evidence.class,
            &table,
            &mut cancelled
        ),
        Err(StopReason::Cancelled { at: None })
    ));
    let mut exhausted = Budget::new(jarde_reader::budget::Limits {
        ir_items: 0,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    });
    assert!(matches!(
        prove_record_component_members(
            &owner,
            &evidence.components,
            &evidence.class,
            &table,
            &mut exhausted
        ),
        Err(StopReason::Budget { .. })
    ));
}

#[test]
fn two_components_of_one_name_are_not_a_one_to_one_mapping() {
    let evidence = read(COUNTER);
    let all = bodies(COUNTER, &evidence.class);
    let table: Vec<Option<&MethodCodeFacts>> = all.iter().map(|body| body.as_ref()).collect();
    // The same declaration twice: each copy alone resolves to Counter's real `count` pair.
    let duplicated = vec![
        evidence.components[0].clone(),
        evidence.components[0].clone(),
    ];
    assert_eq!(
        prove_record_component_members(
            &JvmBytes(evidence.class.this_class.raw().0.clone()),
            &duplicated,
            &evidence.class,
            &table,
            &mut budget()
        ),
        Ok(None)
    );
}

// ---- JV-C 2.3: the three ObjectMethods-backed methods -------------------------------

const HUM: &[u8] = include_bytes!("fixtures/java17-records/Hum.class");

fn bootstraps(bytes: &[u8], class: &ClassFacts) -> Vec<BootstrapMethodFacts> {
    let mut budget = budget();
    let shell = class
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0 == b"BootstrapMethods")
        .expect("fixture carries BootstrapMethods");
    bootstrap_methods(bytes, shell, &class.constant_pool, &mut budget).expect("rows read")
}

fn object_slots(
    bytes: &[u8],
    class: &ClassFacts,
    components: &[RecordComponentFacts],
) -> Option<RecordObjectMethodSlots> {
    let all = bodies(bytes, class);
    let table: Vec<Option<&MethodCodeFacts>> = all.iter().map(|body| body.as_ref()).collect();
    prove_record_object_methods(
        &JvmBytes(class.this_class.raw().0.clone()),
        components,
        class,
        &table,
        &bootstraps(bytes, class),
        &mut budget(),
    )
    .expect("no stop under the test budget")
}

/// Class-file offset of static argument `argument` of bootstrap row `row`, walked from the
/// attribute's own content so no row or argument position is assumed.
fn bootstrap_argument_offset(
    bytes: &[u8],
    class: &ClassFacts,
    row: usize,
    argument: usize,
) -> usize {
    let shell = class
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0 == b"BootstrapMethods")
        .unwrap();
    let mut at = shell.content_span.start as usize + 2;
    for _ in 0..row {
        at += 4 + 2 * u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
    }
    at + 4 + 2 * argument
}

#[test]
fn javac_default_object_methods_are_proved() {
    for bytes in [COUNTER, TICK] {
        let evidence = read(bytes);
        let slots = object_slots(bytes, &evidence.class, &evidence.components).expect("proved");
        let named = |index: u64| {
            let method = &evidence.class.methods[index as usize];
            (method.name.raw().0.clone(), method.access_flags)
        };
        assert_eq!(named(slots.equals_index), (b"equals".to_vec(), 0x0011));
        assert_eq!(named(slots.hash_code_index), (b"hashCode".to_vec(), 0x0011));
        assert_eq!(named(slots.to_string_index), (b"toString".to_vec(), 0x0011));
    }
}

#[test]
fn an_overridden_object_method_is_refused() {
    let evidence = read(HUM);
    assert_eq!(evidence.components.len(), 2);
    assert_eq!(
        object_slots(HUM, &evidence.class, &evidence.components),
        None
    );
}

#[test]
fn swapped_bootstrap_field_handles_are_refused() {
    let evidence = read(COUNTER);
    // The row `hashCode`'s indy names, and the two component handles it lists.
    let hash_code = evidence
        .class
        .methods
        .iter()
        .position(|method| method.name.raw().0 == b"hashCode")
        .unwrap();
    let all = bodies(COUNTER, &evidence.class);
    let indy = &all[hash_code].as_ref().unwrap().operands()[1];
    let row = match &cp_entry(
        &evidence.class.constant_pool,
        indy.constant_pool_index.unwrap(),
    )
    .unwrap()
    .kind
    {
        CpEntryKind::InvokeDynamic {
            bootstrap_method_attr_index,
            ..
        } => usize::from(*bootstrap_method_attr_index),
        _ => panic!("indy operand"),
    };
    let rows = bootstraps(COUNTER, &evidence.class);
    assert_eq!(rows[row].arguments.len(), 4);
    assert_ne!(rows[row].arguments[2], rows[row].arguments[3]);

    let first = bootstrap_argument_offset(COUNTER, &evidence.class, row, 2);
    let second = bootstrap_argument_offset(COUNTER, &evidence.class, row, 3);
    let mut patched = COUNTER.to_vec();
    let (a, b) = (
        u16::from_be_bytes([COUNTER[first], COUNTER[first + 1]]),
        u16::from_be_bytes([COUNTER[second], COUNTER[second + 1]]),
    );
    patched[first..first + 2].copy_from_slice(&b.to_be_bytes());
    patched[second..second + 2].copy_from_slice(&a.to_be_bytes());
    let mutated = read(&patched);
    assert_eq!(
        object_slots(&patched, &mutated.class, &mutated.components),
        None
    );
    // The same bytes with the handles in order are proved: the swap is the only cause.
    patched[first..first + 2].copy_from_slice(&a.to_be_bytes());
    patched[second..second + 2].copy_from_slice(&b.to_be_bytes());
    assert_eq!(patched, COUNTER);
    assert!(object_slots(COUNTER, &evidence.class, &evidence.components).is_some());
}

#[test]
fn an_indy_of_another_object_method_is_refused() {
    let evidence = read(COUNTER);
    let hash_code = evidence
        .class
        .methods
        .iter()
        .position(|method| method.name.raw().0 == b"hashCode")
        .unwrap();
    let all = bodies(COUNTER, &evidence.class);
    let code = all[hash_code].as_ref().unwrap();
    let original = code.operands()[1].constant_pool_index.unwrap();
    let other = evidence
        .class
        .constant_pool
        .iter()
        .find_map(|entry| {
            matches!(&entry.kind, CpEntryKind::InvokeDynamic { name, .. } if name.0 == b"toString")
                .then_some(entry.index)
        })
        .unwrap();
    let at = (code.code_span.start + u64::from(code.instructions[1].bci) + 1) as usize;
    assert_ne!(original, other);
    let mut patched = COUNTER.to_vec();
    patched[at..at + 2].copy_from_slice(&other.to_be_bytes());
    let mutated = read(&patched);
    assert_eq!(
        object_slots(&patched, &mutated.class, &mutated.components),
        None
    );
    // The same bytes with the original call site are proved: the indy identity is the only cause.
    patched[at..at + 2].copy_from_slice(&original.to_be_bytes());
    assert_eq!(patched, COUNTER);
    assert!(object_slots(COUNTER, &evidence.class, &evidence.components).is_some());
}

#[test]
fn object_method_proof_reports_budget_and_cancellation_as_stops() {
    let evidence = read(COUNTER);
    let all = bodies(COUNTER, &evidence.class);
    let table: Vec<Option<&MethodCodeFacts>> = all.iter().map(|body| body.as_ref()).collect();
    let owner = JvmBytes(evidence.class.this_class.raw().0.clone());
    let rows = bootstraps(COUNTER, &evidence.class);
    let mut cancelled = budget();
    cancelled.cancellation_token().cancel();
    assert!(matches!(
        prove_record_object_methods(
            &owner,
            &evidence.components,
            &evidence.class,
            &table,
            &rows,
            &mut cancelled
        ),
        Err(StopReason::Cancelled { at: None })
    ));
    let mut exhausted = Budget::new(jarde_reader::budget::Limits {
        ir_items: 0,
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    });
    assert!(matches!(
        prove_record_object_methods(
            &owner,
            &evidence.components,
            &evidence.class,
            &table,
            &rows,
            &mut exhausted
        ),
        Err(StopReason::Budget { .. })
    ));
}

// ---- JV-C 2.4: the whole record of one prepared physical class --------------------------

const NOT_A_RECORD: &[u8] = include_bytes!("fixtures/NamedMemberFamilyStage1-Member.class");

/// `budget()` widened by the dimensions a snapshot open, a preparation and a body decode bill.
fn wide_budget() -> Budget {
    Budget::new(jarde_reader::budget::Limits {
        input_bytes: 1 << 20,
        archive_entries: 1 << 10,
        entry_bytes: 1 << 20,
        read_bytes: 1 << 20,
        class_headers: 1 << 10,
        method_bodies: 1 << 10,
        analysis_steps: 1 << 20,
        ..budget().limits().clone()
    })
}

fn decide(bytes: &[u8]) -> Result<RecordProjectionDecision, StopReason> {
    let mut budget = wide_budget();
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("fixture opens as a snapshot");
    let read = snapshot
        .prepared_root_class(&mut budget)
        .expect("fixture root class prepares");
    let prepared = PreparedClass::prepare(&read, &mut budget).expect("member table reads");
    prove_prepared_record(&prepared, &mut budget)
}

fn refused(decision: &RecordProjectionDecision) -> &str {
    match decision {
        RecordProjectionDecision::Refused(reason) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn counter_is_proved_as_a_whole_record() {
    let RecordProjectionDecision::Proved(record) = decide(COUNTER).expect("no stop") else {
        panic!("Counter is a record whose members javac regenerates");
    };
    assert_eq!(record.simple_name, "Counter");
    assert_eq!(
        record
            .components
            .iter()
            .map(|component| (component.name.as_str(), component.ty.clone()))
            .collect::<Vec<_>>(),
        vec![("count", Type::Int), ("elapsed", Type::Long)]
    );
    let class = &read(COUNTER).class;
    let method = |index: u64| class.methods[index as usize].name.raw().0.clone();
    assert_eq!(method(record.canonical_constructor.index()), b"<init>");
    assert_eq!(
        record
            .field_indices
            .iter()
            .map(|index| class.fields[*index as usize].name.raw().0.clone())
            .collect::<Vec<_>>(),
        vec![b"count".to_vec(), b"elapsed".to_vec()]
    );
    assert_eq!(
        record
            .accessor_indices
            .iter()
            .map(|index| method(*index))
            .collect::<Vec<_>>(),
        vec![b"count".to_vec(), b"elapsed".to_vec()]
    );
    assert_eq!(method(record.object_methods.equals_index), b"equals");
    assert_eq!(method(record.object_methods.hash_code_index), b"hashCode");
    assert_eq!(method(record.object_methods.to_string_index), b"toString");
}

#[test]
fn custom_canonical_constructor_is_proved_while_unproved_accessors_or_object_methods_refuse() {
    // Tick has a compact constructor and a static counter field: now proved as a Custom canonical
    // constructor with its static field kept in the record body.
    let RecordProjectionDecision::Proved(tick) = decide(TICK).expect("no stop") else {
        panic!("Tick compact constructor with static field should prove as Custom");
    };
    assert!(matches!(
        tick.canonical_constructor,
        RecordCanonicalConstructor::Custom {
            visibility: RecordConstructorVisibility::Public,
            ..
        }
    ));
    // Tock overrides an accessor with side effects: refused by the generated-accessor proof.
    let tock = decide(TOCK).expect("no stop");
    assert!(
        refused(&tock).contains("generated pair"),
        "{}",
        refused(&tock)
    );
    // Hum has exactly the derived members, but its `toString` is the programmer's.
    let hum = decide(HUM).expect("no stop");
    assert!(refused(&hum).contains("ObjectMethods"), "{}", refused(&hum));
}

#[test]
fn a_class_without_a_record_attribute_is_not_a_record() {
    assert_eq!(
        decide(NOT_A_RECORD).expect("no stop"),
        RecordProjectionDecision::NotRecord
    );
}

#[test]
fn standard_release_versions_from_60_onward_are_admitted_and_preview_is_refused() {
    // Java 16 (60.0) and Java 21 (65.0) are standard JVMS releases supporting `Record`.
    for major in [60u16, 65u16] {
        let mut patched = COUNTER.to_vec();
        patched[6..8].copy_from_slice(&major.to_be_bytes());
        let decision = decide(&patched).expect("no stop");
        assert!(
            matches!(decision, RecordProjectionDecision::Proved(_)),
            "major {major}.0 should be proved: {decision:?}"
        );
    }
    // Preview bytecode (`minor == 65535`) is explicitly refused.
    let mut preview = COUNTER.to_vec();
    preview[4..6].copy_from_slice(&65535u16.to_be_bytes());
    let decision = decide(&preview).expect("no stop");
    assert_eq!(
        refused(&decision),
        "class file version is not a standard release >= 60.0"
    );
}

#[test]
fn an_explicit_record_attribute_on_an_older_class_file_is_refused_not_ignored() {
    // `Record` is legal from 60; on 59 the reader forms no record fact, and the explicit
    // attribute is a refusal rather than "not a record".
    let mut patched = COUNTER.to_vec();
    patched[6..8].copy_from_slice(&59u16.to_be_bytes());
    let decision = decide(&patched).expect("no stop");
    assert_eq!(
        refused(&decision),
        "the Record attribute is not legal for this class file"
    );
}

#[test]
fn constructor_parameters_must_name_the_components_in_order() {
    let evidence = read(COUNTER);
    let constructor = &evidence.class.methods[0];
    let shell = constructor
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0 == b"MethodParameters")
        .unwrap();
    let elapsed = evidence
        .class
        .constant_pool
        .iter()
        .find_map(|entry| {
            matches!(&entry.kind, CpEntryKind::Utf8 { bytes } if bytes.0 == b"elapsed")
                .then_some(entry.index)
        })
        .unwrap();
    let at = (shell.content_span.start + 1) as usize;
    let original = u16::from_be_bytes([COUNTER[at], COUNTER[at + 1]]);
    assert_eq!(original, 11, "the first parameter names `count`");
    let mut patched = COUNTER.to_vec();
    patched[at..at + 2].copy_from_slice(&elapsed.to_be_bytes());
    let decision = decide(&patched).expect("no stop");
    assert_eq!(
        refused(&decision),
        "the constructor's MethodParameters do not name the components"
    );
    patched[at..at + 2].copy_from_slice(&original.to_be_bytes());
    assert_eq!(patched, COUNTER);
    assert!(matches!(
        decide(COUNTER).expect("no stop"),
        RecordProjectionDecision::Proved(_)
    ));
}

#[test]
fn the_whole_record_proof_reports_budget_and_cancellation_as_stops() {
    let mut budget = wide_budget();
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(COUNTER.to_vec()), &mut budget)
        .expect("fixture opens");
    let read = snapshot.prepared_root_class(&mut budget).expect("prepares");
    let prepared = PreparedClass::prepare(&read, &mut budget).expect("reads");
    budget.cancellation_token().cancel();
    assert!(matches!(
        prove_prepared_record(&prepared, &mut budget),
        Err(StopReason::Cancelled { at: None })
    ));
    let mut exhausted = Budget::new(jarde_reader::budget::Limits {
        elapsed_millis: u64::MAX,
        ..jarde_reader::budget::Limits::default()
    });
    assert!(matches!(
        prove_prepared_record(&prepared, &mut exhausted),
        Err(StopReason::Budget { .. })
    ));
}

/// Locates the byte offset immediately after the constant pool (`access_flags` of the classfile).
fn class_access_flags_offset(bytes: &[u8]) -> usize {
    let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]) as usize;
    let mut pos = 10usize;
    let mut idx = 1usize;
    while idx < cp_count {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            1 => {
                let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                pos += 2 + len;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                idx += 1;
            }
            other => panic!("unexpected CP tag {other}"),
        }
        idx += 1;
    }
    pos
}

/// Appends a valid 0-entry `Exceptions` attribute to the named method of a classfile without
/// relying on fixed offsets or constant-pool numbers.
fn inject_empty_exceptions_attribute(bytes: &[u8], method_name: &[u8]) -> Vec<u8> {
    let evidence = read(bytes);
    let method = evidence
        .class
        .methods
        .iter()
        .find(|m| m.name.raw().0 == method_name)
        .expect("method present");
    let first_attr = method.attributes.first().expect("method has Code");
    let last_attr = method.attributes.last().expect("method has attributes");
    let attr_count_offset = first_attr.span.start as usize - 2;
    let attr_end_offset = (last_attr.span.start + last_attr.span.length) as usize;

    let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]);
    let cp_end = class_access_flags_offset(bytes);
    let exc_utf8_index = cp_count;
    let mut exc_cp_entry = Vec::with_capacity(3 + b"Exceptions".len());
    exc_cp_entry.push(1u8); // CONSTANT_Utf8
    exc_cp_entry.extend_from_slice(&(b"Exceptions".len() as u16).to_be_bytes());
    exc_cp_entry.extend_from_slice(b"Exceptions");

    let mut exc_attr = Vec::with_capacity(8);
    exc_attr.extend_from_slice(&exc_utf8_index.to_be_bytes());
    exc_attr.extend_from_slice(&2u32.to_be_bytes());
    exc_attr.extend_from_slice(&0u16.to_be_bytes());

    let old_attr_count =
        u16::from_be_bytes([bytes[attr_count_offset], bytes[attr_count_offset + 1]]);
    let mut out = Vec::with_capacity(bytes.len() + exc_cp_entry.len() + exc_attr.len());
    out.extend_from_slice(&bytes[..8]);
    out.extend_from_slice(&(cp_count + 1).to_be_bytes());
    out.extend_from_slice(&bytes[10..cp_end]);
    out.extend_from_slice(&exc_cp_entry);
    out.extend_from_slice(&bytes[cp_end..attr_count_offset]);
    out.extend_from_slice(&(old_attr_count + 1).to_be_bytes());
    out.extend_from_slice(&bytes[attr_count_offset + 2..attr_end_offset]);
    out.extend_from_slice(&exc_attr);
    out.extend_from_slice(&bytes[attr_end_offset..]);
    out
}

#[test]
fn package_private_record_visibility_and_exceptions_attributes_are_enforced() {
    let evidence = read(COUNTER);
    let class_flags_at = class_access_flags_offset(COUNTER);
    let ctor_flags_at = evidence.constructor.attributes[0].span.start as usize - 8;

    // 1. Package-private record with `public` canonical ctor -> MUST prove as Custom(Public), NOT Generated!
    let mut pkg_with_public_ctor = COUNTER.to_vec();
    let pkg_record_flags: u16 = 0x0010 | 0x0020; // ACC_FINAL | ACC_SUPER
    pkg_with_public_ctor[class_flags_at..class_flags_at + 2]
        .copy_from_slice(&pkg_record_flags.to_be_bytes());
    let RecordProjectionDecision::Proved(proved) = decide(&pkg_with_public_ctor).expect("no stop")
    else {
        panic!("package-private record with public ctor should prove as Custom(Public)");
    };
    assert_eq!(proved.access_flags, 0);
    assert!(matches!(
        proved.canonical_constructor,
        RecordCanonicalConstructor::Custom {
            visibility: RecordConstructorVisibility::Public,
            ..
        }
    ));

    // 2. Package-private record with implicit package-private ctor (`0`) -> Generated!
    let mut pkg_implicit = pkg_with_public_ctor.clone();
    pkg_implicit[ctor_flags_at..ctor_flags_at + 2].copy_from_slice(&0u16.to_be_bytes());
    let RecordProjectionDecision::Proved(proved) = decide(&pkg_implicit).expect("no stop") else {
        panic!("package-private record with implicit package-private ctor should prove");
    };
    assert!(matches!(
        proved.canonical_constructor,
        RecordCanonicalConstructor::Generated(_)
    ));

    // 3. Package-private record with `protected` canonical ctor (`0x0004`) -> Custom(Protected)!
    let mut pkg_protected = pkg_with_public_ctor.clone();
    pkg_protected[ctor_flags_at..ctor_flags_at + 2].copy_from_slice(&0x0004u16.to_be_bytes());
    let RecordProjectionDecision::Proved(proved) = decide(&pkg_protected).expect("no stop") else {
        panic!("package-private record with protected ctor should prove as Custom(Protected)");
    };
    assert!(matches!(
        proved.canonical_constructor,
        RecordCanonicalConstructor::Custom {
            visibility: RecordConstructorVisibility::Protected,
            ..
        }
    ));

    // 4. Public record with `ACC_VARARGS` (`0x0081`) or package-private (`0`) ctor -> Refused!
    for bad_ctor_flags in [0x0081u16, 0x0004u16, 0x0000u16, 0x0002u16] {
        let mut bad = COUNTER.to_vec();
        bad[ctor_flags_at..ctor_flags_at + 2].copy_from_slice(&bad_ctor_flags.to_be_bytes());
        let decision = decide(&bad).expect("no stop");
        assert!(
            matches!(decision, RecordProjectionDecision::Refused(_)),
            "flags 0x{bad_ctor_flags:04x} on public record must refuse, got {decision:?}"
        );
    }

    // 5. `Exceptions` attribute on canonical constructor or any omitted generated member -> Refused!
    let ctor_exc = inject_empty_exceptions_attribute(COUNTER, b"<init>");
    let decision = decide(&ctor_exc).expect("no stop");
    assert!(
        refused(&decision).contains("Exceptions"),
        "canonical constructor with Exceptions must refuse: {decision:?}"
    );
    for omitted in [
        &b"count"[..],
        &b"equals"[..],
        &b"hashCode"[..],
        &b"toString"[..],
    ] {
        let mutated = inject_empty_exceptions_attribute(COUNTER, omitted);
        let decision = decide(&mutated).expect("no stop");
        assert!(
            refused(&decision).contains("Exceptions"),
            "omitted member {} with Exceptions must refuse: {decision:?}",
            String::from_utf8_lossy(omitted)
        );
    }
}

struct TempDirGuard(std::path::PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("jarde-{prefix}-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile_java_release(
    release: &str,
    package_dir: &str,
    file_name: &str,
    source: &str,
) -> TempDirGuard {
    let dir = TempDirGuard::new("nested-record-unit");
    let src_dir = dir.0.join("src").join(package_dir);
    let out_dir = dir.0.join("classes");
    std::fs::create_dir_all(&src_dir).expect("mkdir src");
    std::fs::create_dir_all(&out_dir).expect("mkdir classes");
    let src_file = src_dir.join(file_name);
    std::fs::write(&src_file, source).expect("write java source");
    let output = std::process::Command::new("javac")
        .args(["--release", release, "-d"])
        .arg(&out_dir)
        .arg(&src_file)
        .output()
        .expect("javac runs");
    assert!(
        output.status.success(),
        "javac --release {release} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    dir
}

/// Appends an empty `NestMembers` attribute (`number_of_classes = 0`) to a classfile's ClassFile
/// attribute table without hardcoded offsets.
fn inject_empty_nest_members_attribute(bytes: &[u8]) -> Vec<u8> {
    let mut b = budget();
    let class = class_facts(bytes, &mut b).expect("class_facts");
    let first_attr = class.attributes.first().expect("class has attributes");
    let last_attr = class.attributes.last().expect("class has attributes");
    let attr_count_offset = first_attr.span.start as usize - 2;
    let attr_end_offset = (last_attr.span.start + last_attr.span.length) as usize;

    let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]);
    let cp_end = class_access_flags_offset(bytes);
    let nm_utf8_index = cp_count;
    let mut nm_cp_entry = Vec::with_capacity(3 + b"NestMembers".len());
    nm_cp_entry.push(1u8); // CONSTANT_Utf8
    nm_cp_entry.extend_from_slice(&(b"NestMembers".len() as u16).to_be_bytes());
    nm_cp_entry.extend_from_slice(b"NestMembers");

    let mut nm_attr = Vec::with_capacity(8);
    nm_attr.extend_from_slice(&nm_utf8_index.to_be_bytes());
    nm_attr.extend_from_slice(&2u32.to_be_bytes());
    nm_attr.extend_from_slice(&0u16.to_be_bytes());

    let old_attr_count =
        u16::from_be_bytes([bytes[attr_count_offset], bytes[attr_count_offset + 1]]);
    let mut out = Vec::with_capacity(bytes.len() + nm_cp_entry.len() + nm_attr.len());
    out.extend_from_slice(&bytes[..8]);
    out.extend_from_slice(&(cp_count + 1).to_be_bytes());
    out.extend_from_slice(&bytes[10..cp_end]);
    out.extend_from_slice(&nm_cp_entry);
    out.extend_from_slice(&bytes[cp_end..attr_count_offset]);
    out.extend_from_slice(&(old_attr_count + 1).to_be_bytes());
    out.extend_from_slice(&bytes[attr_count_offset + 2..attr_end_offset]);
    out.extend_from_slice(&nm_attr);
    out.extend_from_slice(&bytes[attr_end_offset..]);
    out
}

#[test]
fn static_nested_records_across_four_visibilities_and_constructors_prove_under_jdk17_and_21() {
    const SOURCE: &str = r#"package nestrec;

public class Host {
    public record PubRec(int a, long b) {}
    protected record ProtRec(int a) {}
    record PkgRec(String s) {}
    private record PrivRec(int a) {}
    public record EmptyRec() {}

    protected record ProtPubCtor(int a) {
        public ProtPubCtor(int a) { this.a = a; }
    }
    protected record ProtCompact(int a) {
        protected ProtCompact { if (a < 0) a = 0; }
    }
    record PkgPubCtor(int a) {
        public PkgPubCtor(int a) { this.a = a; }
    }
    private record PrivPubCtor(int a) {
        public PrivPubCtor(int a) { this.a = a; }
    }
    private record PrivProtCtor(int a) {
        protected PrivProtCtor(int a) { this.a = a; }
    }
    private record PrivPkgCompact(int a) {
        PrivPkgCompact { if (a < 0) a = 0; }
    }
    private record PrivOwnCompact(int a) {
        private PrivOwnCompact { if (a < 0) a = 0; }
    }

    void methodWithLocal() {
        record LocalRec(int x) {}
        new LocalRec(1);
    }
}
"#;
    const ACC_PRIVATE: u16 = 0x0002;
    const ACC_PROTECTED: u16 = 0x0004;
    const ACC_STATIC: u16 = 0x0008;
    const ACC_FINAL: u16 = 0x0010;

    for release in ["17", "21"] {
        let dir = compile_java_release(release, "nestrec", "Host.java", SOURCE);
        let load = |cls: &str| {
            std::fs::read(dir.0.join("classes/nestrec").join(format!("{cls}.class")))
                .unwrap_or_else(|e| panic!("missing {cls}.class: {e}"))
        };

        // 1. Implicit canonical constructors across all 4 visibilities + 0-component.
        for (cls, simple, vis_flag, member_flags) in [
            (
                "Host$PubRec",
                "PubRec",
                ACC_PUBLIC,
                ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
            ),
            (
                "Host$ProtRec",
                "ProtRec",
                ACC_PROTECTED,
                ACC_PROTECTED | ACC_STATIC | ACC_FINAL,
            ),
            ("Host$PkgRec", "PkgRec", 0, ACC_STATIC | ACC_FINAL),
            (
                "Host$PrivRec",
                "PrivRec",
                ACC_PRIVATE,
                ACC_PRIVATE | ACC_STATIC | ACC_FINAL,
            ),
            (
                "Host$EmptyRec",
                "EmptyRec",
                ACC_PUBLIC,
                ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
            ),
        ] {
            let bytes = load(cls);
            let RecordProjectionDecision::Proved(proved) = decide(&bytes).expect("no stop") else {
                panic!("release {release} {cls} should prove as StaticMember record");
            };
            assert_eq!(proved.access_flags, vis_flag, "{cls} access_flags");
            assert_eq!(proved.simple_name, simple, "{cls} simple_name");
            assert_eq!(
                proved.nesting,
                RecordNesting::StaticMember {
                    outer_class: JvmBytes(b"nestrec/Host".to_vec()),
                    simple_name: simple.to_owned(),
                    nest_host: JvmBytes(b"nestrec/Host".to_vec()),
                    member_access_flags: member_flags,
                },
                "{cls} nesting"
            );
            assert!(
                matches!(
                    proved.canonical_constructor,
                    RecordCanonicalConstructor::Generated(_)
                ),
                "{cls} implicit ctor should be Generated, got {:?}",
                proved.canonical_constructor
            );
        }

        // 2. Explicit wider-visibility and compact canonical constructors across the 4-level lattice.
        for (cls, expected_rec_vis, expected_ctor_vis) in [
            (
                "Host$ProtPubCtor",
                ACC_PROTECTED,
                RecordConstructorVisibility::Public,
            ),
            (
                "Host$ProtCompact",
                ACC_PROTECTED,
                RecordConstructorVisibility::Protected,
            ),
            ("Host$PkgPubCtor", 0, RecordConstructorVisibility::Public),
            (
                "Host$PrivPubCtor",
                ACC_PRIVATE,
                RecordConstructorVisibility::Public,
            ),
            (
                "Host$PrivProtCtor",
                ACC_PRIVATE,
                RecordConstructorVisibility::Protected,
            ),
            (
                "Host$PrivPkgCompact",
                ACC_PRIVATE,
                RecordConstructorVisibility::PackagePrivate,
            ),
            (
                "Host$PrivOwnCompact",
                ACC_PRIVATE,
                RecordConstructorVisibility::Private,
            ),
        ] {
            let bytes = load(cls);
            let RecordProjectionDecision::Proved(proved) = decide(&bytes).expect("no stop") else {
                panic!("release {release} {cls} should prove as Custom canonical ctor record");
            };
            assert_eq!(
                proved.access_flags, expected_rec_vis,
                "{cls} record visibility"
            );
            assert!(
                matches!(
                    proved.canonical_constructor,
                    RecordCanonicalConstructor::Custom { visibility, .. } if visibility == expected_ctor_vis
                ),
                "{cls} expected Custom({expected_ctor_vis:?}), got {:?}",
                proved.canonical_constructor
            );
        }

        // 3. Local record inside a method (EnclosingMethod + outer_class_index == 0) MUST refuse!
        let local_bytes = load("Host$1LocalRec");
        let local_decision = decide(&local_bytes).expect("no stop");
        assert!(
            matches!(local_decision, RecordProjectionDecision::Refused(_)),
            "release {release} local record must refuse, got {local_decision:?}"
        );
    }
}

#[test]
fn nested_record_malformed_flags_and_nest_attributes_are_refused() {
    const SOURCE: &str = r#"package badnest;

public class Box {
    private record Priv(int a) {}
    protected record Prot(int a) {}
}
"#;
    let dir = compile_java_release("17", "badnest", "Box.java", SOURCE);
    let priv_bytes = std::fs::read(dir.0.join("classes/badnest/Box$Priv.class")).unwrap();
    let prot_bytes = std::fs::read(dir.0.join("classes/badnest/Box$Prot.class")).unwrap();

    // Baseline proves cleanly.
    assert!(matches!(
        decide(&priv_bytes).expect("no stop"),
        RecordProjectionDecision::Proved(_)
    ));
    assert!(matches!(
        decide(&prot_bytes).expect("no stop"),
        RecordProjectionDecision::Proved(_)
    ));

    // 1. ClassFile.access_flags mismatch with InnerClasses self-row visibility:
    //    `private record Priv` has ClassFile 0x0030; flipping ACC_PUBLIC (0x0031) MUST refuse!
    let mut bad_priv_class_flags = priv_bytes.clone();
    let priv_flags_at = class_access_flags_offset(&priv_bytes);
    bad_priv_class_flags[priv_flags_at..priv_flags_at + 2]
        .copy_from_slice(&(0x0031u16).to_be_bytes());
    let dec = decide(&bad_priv_class_flags).expect("no stop");
    assert!(
        refused(&dec).contains("ClassFile access_flags disagree"),
        "private record with ACC_PUBLIC ClassFile flags must refuse: {dec:?}"
    );

    //    `protected record Prot` has ClassFile 0x0031; clearing ACC_PUBLIC (0x0030) MUST refuse!
    let mut bad_prot_class_flags = prot_bytes.clone();
    let prot_flags_at = class_access_flags_offset(&prot_bytes);
    bad_prot_class_flags[prot_flags_at..prot_flags_at + 2]
        .copy_from_slice(&(0x0030u16).to_be_bytes());
    let dec = decide(&bad_prot_class_flags).expect("no stop");
    assert!(
        refused(&dec).contains("ClassFile access_flags disagree"),
        "protected record without ACC_PUBLIC ClassFile flags must refuse: {dec:?}"
    );

    // 2. Missing ACC_STATIC on InnerClasses self-row MUST refuse!
    let mut b = budget();
    let priv_facts = class_facts(&priv_bytes, &mut b).expect("class_facts");
    let inner_shell = priv_facts
        .attributes
        .iter()
        .find(|s| s.name.raw().0 == b"InnerClasses")
        .expect("InnerClasses");
    let inner_start = inner_shell.content_span.start as usize;
    let num_classes = u16::from_be_bytes([priv_bytes[inner_start], priv_bytes[inner_start + 1]]);
    let mut patched_no_static = priv_bytes.clone();
    let mut patched_count = 0;
    for i in 0..usize::from(num_classes) {
        let row_at = inner_start + 2 + i * 8;
        let cls_idx = u16::from_be_bytes([priv_bytes[row_at], priv_bytes[row_at + 1]]);
        if let Ok(CpEntryKind::Class { name, .. }) =
            cp_entry(&priv_facts.constant_pool, cls_idx).map(|e| &e.kind)
            && name.0 == b"badnest/Box$Priv"
        {
            let flags = u16::from_be_bytes([priv_bytes[row_at + 6], priv_bytes[row_at + 7]]);
            assert_eq!(flags, 0x001a); // ACC_PRIVATE | ACC_STATIC | ACC_FINAL
            let cleared = flags & !0x0008;
            patched_no_static[row_at + 6..row_at + 8].copy_from_slice(&cleared.to_be_bytes());
            patched_count += 1;
        }
    }
    assert_eq!(patched_count, 1);
    let dec = decide(&patched_no_static).expect("no stop");
    assert!(
        refused(&dec).contains("static final member record"),
        "missing ACC_STATIC on InnerClasses self-row must refuse: {dec:?}"
    );

    // 3. Simultaneous NestHost + empty NestMembers (JVMS §4.7.28/29) MUST refuse!
    let both_nest = inject_empty_nest_members_attribute(&priv_bytes);
    let dec = decide(&both_nest).expect("no stop");
    assert!(
        refused(&dec).contains("both NestHost and NestMembers"),
        "child with both NestHost and empty NestMembers must refuse: {dec:?}"
    );

    // 4. Non-static extra field on a nested record MUST refuse (clear ACC_STATIC on static field).
    const WITH_STATIC: &str = r#"package badnest;
public class WithExtra {
    public record Rec(int a) {
        public static int extra = 1;
    }
}
"#;
    let dir2 = compile_java_release("17", "badnest", "WithExtra.java", WITH_STATIC);
    let extra_bytes = std::fs::read(dir2.0.join("classes/badnest/WithExtra$Rec.class")).unwrap();
    assert!(matches!(
        decide(&extra_bytes).expect("no stop"),
        RecordProjectionDecision::Proved(_)
    ));
    let mut b2 = budget();
    let extra_facts = class_facts(&extra_bytes, &mut b2).expect("class_facts");
    let extra_field = extra_facts
        .fields
        .iter()
        .find(|f| f.name.raw().0 == b"extra")
        .expect("extra field");
    // Locate the field's access_flags right before its name_index & descriptor_index & attrs.
    let first_attr_span = extra_field
        .attributes
        .first()
        .map(|a| a.span.start as usize);
    // `extra` has ConstantValue? Wait: non-final static field has no ConstantValue (0 attrs).
    // Search for the exact 6-byte header (access_flags=0x0009, name_index, descriptor_index) after cp_end.
    let cp_end = class_access_flags_offset(&extra_bytes);
    let name_idx = extra_facts
        .constant_pool
        .iter()
        .find_map(|e| {
            matches!(&e.kind, CpEntryKind::Utf8 { bytes } if bytes.0 == b"extra").then_some(e.index)
        })
        .expect("extra utf8");
    let desc_idx = extra_facts
        .constant_pool
        .iter()
        .find_map(|e| {
            matches!(&e.kind, CpEntryKind::Utf8 { bytes } if bytes.0 == b"I").then_some(e.index)
        })
        .expect("I utf8");
    let mut pattern = Vec::with_capacity(6);
    pattern.extend_from_slice(&extra_field.access_flags.to_be_bytes());
    pattern.extend_from_slice(&name_idx.to_be_bytes());
    pattern.extend_from_slice(&desc_idx.to_be_bytes());
    let field_at = first_attr_span.map(|start| start - 8).unwrap_or_else(|| {
        cp_end
            + extra_bytes[cp_end..]
                .windows(6)
                .position(|w| w == pattern.as_slice())
                .expect("locate extra field header")
    });
    let mut non_static_extra = extra_bytes.clone();
    let cleared_static = extra_field.access_flags & !0x0008;
    non_static_extra[field_at..field_at + 2].copy_from_slice(&cleared_static.to_be_bytes());
    let dec = decide(&non_static_extra).expect("no stop");
    assert!(
        refused(&dec).contains("non-static non-component field"),
        "extra non-static field must refuse: {dec:?}"
    );
}
