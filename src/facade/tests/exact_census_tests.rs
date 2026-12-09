use super::*;
use jarde_query::query::{
    ConsumerKind, ConsumerSchema, QueryRelation, QueryRequest, QueryTarget,
    execute_with_read_mode_and_prefilter,
};
use jarde_query::xref::{CandidateFilter, scan_candidates_with_read_mode_and_prefilter};
use jarde_reader::artifact::EntryReadMode;
use jarde_reader::budget::{Budget, Limits};
use jarde_reader::model::{
    ArchiveNameBytes, ContainerId, ContainerOrigin, JvmBytes, PhysicalClassLocation,
    PhysicalEntryId, SymbolRef,
};
use jarde_reader::view::{PhysicalScope, PhysicalView};

fn wide_limits() -> Limits {
    Limits {
        input_bytes: 16 << 20,
        archive_entries: 10_000,
        entry_bytes: 16 << 20,
        read_bytes: 16 << 20,
        class_bytes: 16 << 20,
        attribute_bytes: 16 << 20,
        code_bytes: 16 << 20,
        result_items: 100_000,
        output_bytes: 16 << 20,
        class_headers: 10_000,
        method_bodies: 10_000,
        ir_items: 1 << 20,
        ir_edges: 1 << 20,
        analysis_steps: 1 << 20,
        normalization_clones: 1 << 20,
        nested_depth: 8,
        dependency_depth: 8,
        elapsed_millis: u64::MAX,
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for (name, data) in entries {
        let offset = u32::try_from(out.len()).expect("zip offset");
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let len = u32::try_from(data.len()).expect("entry len");

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&len.to_le_bytes());
        cd.extend_from_slice(&len.to_le_bytes());
        cd.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap().to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }
    let cd_offset = u32::try_from(out.len()).expect("cd offset");
    let cd_len = u32::try_from(cd.len()).expect("cd len");
    let count = u16::try_from(entries.len()).expect("entry count");
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn push_utf8(pool: &mut Vec<u8>, text: &[u8]) {
    pool.push(1);
    pool.extend_from_slice(&u16::try_from(text.len()).unwrap().to_be_bytes());
    pool.extend_from_slice(text);
}

/// Builds a valid Java 17 classfile carrying:
/// - `Code` with `getstatic` (`p/Target.f:I`), `invokestatic` (`p/Target.m:(Lp/Foo:Bar;)V`),
///   `invokevirtual` (`java/lang/invoke/MethodHandle.invoke:(Ljava/lang/String;)I`),
///   `invokedynamic` (empty-owner `dynCall:(I)V`), `ldc` (`CONSTANT_Dynamic` empty-owner `dynVal:I`)
/// - Field with non-standard descriptors (`Lp/Foo.Bar;`, `[Lp/Foo[0];`)
/// - `EnclosingMethod` (`p/Host`, `enclosing:(I)V`)
/// - `BootstrapMethods` attribute for `InvokeDynamic` + `Dynamic`
fn build_rich_consumer_classfile() -> Vec<u8> {
    let mut pool = Vec::new();
    // #1 Utf8 "p/RichConsumer"
    push_utf8(&mut pool, b"p/RichConsumer");
    // #2 Class #1
    pool.extend_from_slice(&[7, 0, 1]);
    // #3 Utf8 "java/lang/Object"
    push_utf8(&mut pool, b"java/lang/Object");
    // #4 Class #3
    pool.extend_from_slice(&[7, 0, 3]);
    // #5 Utf8 "p/Target"
    push_utf8(&mut pool, b"p/Target");
    // #6 Class #5
    pool.extend_from_slice(&[7, 0, 5]);
    // #7 Utf8 "f"
    push_utf8(&mut pool, b"f");
    // #8 Utf8 "I"
    push_utf8(&mut pool, b"I");
    // #9 NameAndType #7:#8
    pool.extend_from_slice(&[12, 0, 7, 0, 8]);
    // #10 FieldRef #6.#9
    pool.extend_from_slice(&[9, 0, 6, 0, 9]);
    // #11 Utf8 "m"
    push_utf8(&mut pool, b"m");
    // #12 Utf8 "(Lp/Foo:Bar;)V"
    push_utf8(&mut pool, b"(Lp/Foo:Bar;)V");
    // #13 NameAndType #11:#12
    pool.extend_from_slice(&[12, 0, 11, 0, 12]);
    // #14 MethodRef #6.#13
    pool.extend_from_slice(&[10, 0, 6, 0, 13]);
    // #15 Utf8 "java/lang/invoke/MethodHandle"
    push_utf8(&mut pool, b"java/lang/invoke/MethodHandle");
    // #16 Class #15
    pool.extend_from_slice(&[7, 0, 15]);
    // #17 Utf8 "invoke"
    push_utf8(&mut pool, b"invoke");
    // #18 Utf8 "(Ljava/lang/String;)I"
    push_utf8(&mut pool, b"(Ljava/lang/String;)I");
    // #19 NameAndType #17:#18
    pool.extend_from_slice(&[12, 0, 17, 0, 18]);
    // #20 MethodRef #16.#19
    pool.extend_from_slice(&[10, 0, 16, 0, 19]);
    // #21 Utf8 "dynCall"
    push_utf8(&mut pool, b"dynCall");
    // #22 Utf8 "(I)V"
    push_utf8(&mut pool, b"(I)V");
    // #23 NameAndType #21:#22
    pool.extend_from_slice(&[12, 0, 21, 0, 22]);
    // #24 InvokeDynamic bsm=0 nat=#23
    pool.extend_from_slice(&[18, 0, 0, 0, 23]);
    // #25 Utf8 "dynVal"
    push_utf8(&mut pool, b"dynVal");
    // #26 NameAndType #25:#8
    pool.extend_from_slice(&[12, 0, 25, 0, 8]);
    // #27 Dynamic bsm=0 nat=#26
    pool.extend_from_slice(&[17, 0, 0, 0, 26]);
    // #28 MethodHandle REF_invokeStatic(6) -> #14
    pool.extend_from_slice(&[15, 6, 0, 14]);
    // #29 Utf8 "Code"
    push_utf8(&mut pool, b"Code");
    // #30 Utf8 "run"
    push_utf8(&mut pool, b"run");
    // #31 Utf8 "()V"
    push_utf8(&mut pool, b"()V");
    // #32 Utf8 "EnclosingMethod"
    push_utf8(&mut pool, b"EnclosingMethod");
    // #33 Utf8 "p/Host"
    push_utf8(&mut pool, b"p/Host");
    // #34 Class #33
    pool.extend_from_slice(&[7, 0, 33]);
    // #35 Utf8 "enclosing"
    push_utf8(&mut pool, b"enclosing");
    // #36 NameAndType #35:#22
    pool.extend_from_slice(&[12, 0, 35, 0, 22]);
    // #37 Utf8 "BootstrapMethods"
    push_utf8(&mut pool, b"BootstrapMethods");
    // #38 Utf8 "fieldDot"
    push_utf8(&mut pool, b"fieldDot");
    // #39 Utf8 "Lp/Foo.Bar;"
    push_utf8(&mut pool, b"Lp/Foo.Bar;");
    // #40 Utf8 "fieldBracket"
    push_utf8(&mut pool, b"fieldBracket");
    // #41 Utf8 "[Lp/Foo[0];"
    push_utf8(&mut pool, b"[Lp/Foo[0];");

    let count = 42u16;
    let mut cf = 0xCAFE_BABEu32.to_be_bytes().to_vec();
    cf.extend_from_slice(&0u16.to_be_bytes());
    cf.extend_from_slice(&61u16.to_be_bytes()); // Java 17
    cf.extend_from_slice(&count.to_be_bytes());
    cf.extend_from_slice(&pool);
    cf.extend_from_slice(&0x0021u16.to_be_bytes()); // public super
    cf.extend_from_slice(&2u16.to_be_bytes()); // this_class
    cf.extend_from_slice(&4u16.to_be_bytes()); // super_class
    cf.extend_from_slice(&0u16.to_be_bytes()); // interfaces_count

    // 2 fields carrying non-standard descriptor names
    cf.extend_from_slice(&2u16.to_be_bytes());
    // field 1: fieldDot : Lp/Foo.Bar;
    cf.extend_from_slice(&0x0001u16.to_be_bytes());
    cf.extend_from_slice(&38u16.to_be_bytes());
    cf.extend_from_slice(&39u16.to_be_bytes());
    cf.extend_from_slice(&0u16.to_be_bytes());
    // field 2: fieldBracket : [Lp/Foo[0];
    cf.extend_from_slice(&0x0001u16.to_be_bytes());
    cf.extend_from_slice(&40u16.to_be_bytes());
    cf.extend_from_slice(&41u16.to_be_bytes());
    cf.extend_from_slice(&0u16.to_be_bytes());

    // 1 method: run()V with Code referencing #10, #14, #20, #24, #27
    cf.extend_from_slice(&1u16.to_be_bytes());
    cf.extend_from_slice(&0x0009u16.to_be_bytes()); // public static
    cf.extend_from_slice(&30u16.to_be_bytes()); // run
    cf.extend_from_slice(&31u16.to_be_bytes()); // ()V
    cf.extend_from_slice(&1u16.to_be_bytes()); // 1 attribute (Code)
    let code: Vec<u8> = vec![
        0xb2, 0, 10,   // getstatic #10
        0x57, // pop
        0x01, // aconst_null
        0xb8, 0, 14,   // invokestatic #14
        0x01, // aconst_null (MethodHandle)
        0x01, // aconst_null (String)
        0xb6, 0, 20,   // invokevirtual #20
        0x57, // pop
        0x03, // iconst_0
        0xba, 0, 24, 0, 0, // invokedynamic #24
        0x12, 27,   // ldc #27 (CONSTANT_Dynamic)
        0x57, // pop
        0xb1, // return
    ];
    let mut code_attr = Vec::new();
    code_attr.extend_from_slice(&4u16.to_be_bytes()); // max_stack
    code_attr.extend_from_slice(&2u16.to_be_bytes()); // max_locals
    code_attr.extend_from_slice(&u32::try_from(code.len()).unwrap().to_be_bytes());
    code_attr.extend_from_slice(&code);
    code_attr.extend_from_slice(&0u16.to_be_bytes()); // exception_table_length
    code_attr.extend_from_slice(&0u16.to_be_bytes()); // attributes_count
    cf.extend_from_slice(&29u16.to_be_bytes()); // "Code"
    cf.extend_from_slice(&u32::try_from(code_attr.len()).unwrap().to_be_bytes());
    cf.extend_from_slice(&code_attr);

    // 2 class attributes: EnclosingMethod + BootstrapMethods
    cf.extend_from_slice(&2u16.to_be_bytes());
    // EnclosingMethod (#34, #36)
    cf.extend_from_slice(&32u16.to_be_bytes());
    cf.extend_from_slice(&4u32.to_be_bytes());
    cf.extend_from_slice(&34u16.to_be_bytes());
    cf.extend_from_slice(&36u16.to_be_bytes());
    // BootstrapMethods (1 entry: bsm=#28, 0 args)
    cf.extend_from_slice(&37u16.to_be_bytes());
    cf.extend_from_slice(&6u32.to_be_bytes());
    cf.extend_from_slice(&1u16.to_be_bytes()); // num_bootstrap_methods
    cf.extend_from_slice(&28u16.to_be_bytes()); // bootstrap_method_ref
    cf.extend_from_slice(&0u16.to_be_bytes()); // num_bootstrap_arguments

    cf
}

/// Builds a valid large-CP unrelated classfile with 800 distinct classes + 800 member shapes
/// (saturating a 256-byte CpBloom) that references NONE of `p/RichConsumer`'s symbols.
fn build_large_unrelated_classfile() -> Vec<u8> {
    let mut pool = Vec::new();
    let mut slot: u16 = 1;
    // #1 Utf8 "org/heavy/Unrelated"
    push_utf8(&mut pool, b"org/heavy/Unrelated");
    slot += 1;
    // #2 Class #1
    pool.extend_from_slice(&[7, 0, 1]);
    slot += 1;
    // #3 Utf8 "java/lang/Object"
    push_utf8(&mut pool, b"java/lang/Object");
    slot += 1;
    // #4 Class #3
    pool.extend_from_slice(&[7, 0, 3]);
    slot += 1;

    for i in 0..800u16 {
        let cls_name = format!("org/heavy/Filler_{i:04}");
        let utf_cls = slot;
        push_utf8(&mut pool, cls_name.as_bytes());
        slot += 1;
        let cls_idx = slot;
        pool.push(7);
        pool.extend_from_slice(&utf_cls.to_be_bytes());
        slot += 1;

        let m_name = format!("fillerMethod_{i:04}");
        let utf_name = slot;
        push_utf8(&mut pool, m_name.as_bytes());
        slot += 1;
        let m_desc = format!("(L{cls_name};)J");
        let utf_desc = slot;
        push_utf8(&mut pool, m_desc.as_bytes());
        slot += 1;
        let nat_idx = slot;
        pool.push(12);
        pool.extend_from_slice(&utf_name.to_be_bytes());
        pool.extend_from_slice(&utf_desc.to_be_bytes());
        slot += 1;
        pool.push(10);
        pool.extend_from_slice(&cls_idx.to_be_bytes());
        pool.extend_from_slice(&nat_idx.to_be_bytes());
        slot += 1;
    }

    let mut cf = 0xCAFE_BABEu32.to_be_bytes().to_vec();
    cf.extend_from_slice(&0u16.to_be_bytes());
    cf.extend_from_slice(&52u16.to_be_bytes());
    cf.extend_from_slice(&slot.to_be_bytes());
    cf.extend_from_slice(&pool);
    cf.extend_from_slice(&0x0021u16.to_be_bytes());
    cf.extend_from_slice(&2u16.to_be_bytes());
    cf.extend_from_slice(&4u16.to_be_bytes());
    for _ in 0..4 {
        cf.extend_from_slice(&0u16.to_be_bytes());
    }
    cf
}

#[test]
fn exact_census_index_has_zero_false_negatives_and_zero_large_cp_false_positives() {
    let rich = build_rich_consumer_classfile();
    let unrelated = build_large_unrelated_classfile();
    let jar = store_zip(&[
        ("p/RichConsumer.class", &rich),
        ("org/heavy/Unrelated.class", &unrelated),
    ]);

    let engine = Engine::new();
    let mut open_budget = Budget::new(wide_limits());
    let snapshot = engine
        .open(ArtifactInput::bytes(jar), &mut open_budget)
        .expect("open jar");
    let inventory = engine
        .collect_source_tree_inventory(&snapshot, &PhysicalScope::SnapshotAll, &mut open_budget)
        .expect("collect inventory");
    assert_eq!(inventory.declarations.len(), 2);
    let index = &inventory.census_index;

    let unrelated_loc = inventory
        .declarations
        .iter()
        .find(|d| d.declaration.this_class.raw().0 == b"org/heavy/Unrelated")
        .expect("unrelated class")
        .definition
        .location
        .clone();

    // Unconfirmed / unindexed location always falls back conservatively to `true`.
    let missing_loc = PhysicalClassLocation::ArchiveEntry {
        entry: PhysicalEntryId {
            origin: ContainerOrigin {
                snapshot: snapshot.id().clone(),
                root_container: ContainerId("root".into()),
                steps: Vec::new(),
            },
            ordinal: 999,
            raw_name: ArchiveNameBytes(b"p/Unconfirmed.class".to_vec()),
        },
    };
    assert!(index.may_mention_owner(&missing_loc, b"p/Anything"));
    assert!(index.may_mention_member_shape(&missing_loc, b"anything", b"()V"));
    assert!(index.may_mention_symbol(
        &missing_loc,
        &SymbolRef::Method {
            owner: JvmBytes(b"p/Anything".to_vec()),
            name: JvmBytes(b"m".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        }
    ));

    // Malformed classfile bytes are not indexed and stay conservative `true`.
    let mut bad_builder = ExactCensusBuilder::default();
    bad_builder.insert_classfile(missing_loc.clone(), b"not-a-classfile");
    let bad_index = bad_builder.finish();
    assert!(bad_index.may_mention_owner(&missing_loc, b"p/Anything"));
    assert!(bad_index.may_mention_member_shape(&missing_loc, b"anything", b"()V"));

    // All structural consumer categories except Resource.
    let consumers = ConsumerSchema::new(
        1,
        [
            ConsumerKind::Invocation,
            ConsumerKind::Field,
            ConsumerKind::Type,
            ConsumerKind::Constant,
            ConsumerKind::Exception,
            ConsumerKind::Signature,
            ConsumerKind::Annotation,
            ConsumerKind::InnerNest,
            ConsumerKind::Module,
            ConsumerKind::Bootstrap,
        ],
    );

    // 1. Differential checks for `Owner` filter (including non-standard descriptor names).
    for owner in [
        b"p/Target".as_slice(),
        b"p/Foo:Bar",
        b"p/Foo.Bar",
        b"p/Foo[0]",
        b"p/Host",
        b"java/lang/invoke/MethodHandle",
    ] {
        // Large-CP unrelated class must NOT suffer saturation false positive.
        assert!(
            !index.may_mention_owner(&unrelated_loc, owner),
            "false positive on large-CP unrelated class for owner {:?}",
            String::from_utf8_lossy(owner)
        );
        let mut unfiltered_budget = Budget::new(wide_limits());
        let unfiltered = scan_candidates_with_read_mode_and_prefilter(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &consumers,
            CandidateFilter::Owner {
                owner: JvmBytes(owner.to_vec()),
            },
            0,
            EntryReadMode::Direct,
            &mut unfiltered_budget,
            &mut |_| true,
        )
        .expect("unfiltered owner scan");
        assert!(
            !unfiltered.items.is_empty(),
            "expected hits for owner {:?}",
            String::from_utf8_lossy(owner)
        );

        let mut filtered_budget = Budget::new(wide_limits());
        let filtered = scan_candidates_with_read_mode_and_prefilter(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &consumers,
            CandidateFilter::Owner {
                owner: JvmBytes(owner.to_vec()),
            },
            0,
            EntryReadMode::Direct,
            &mut filtered_budget,
            &mut |loc| index.may_mention_owner(loc, owner),
        )
        .expect("filtered owner scan");

        assert_eq!(
            filtered.items,
            unfiltered.items,
            "owner filter mismatch for {:?}",
            String::from_utf8_lossy(owner)
        );
        assert!(
            filtered_budget.usage().entry_bytes < unfiltered_budget.usage().entry_bytes,
            "expected large unrelated class to be skipped without decompression"
        );
    }

    // 2. Differential checks for `Symbol` filter (Class, Field, Method, EnclosingMethod,
    //    empty-owner Dynamic & InvokeDynamic).
    let symbols = [
        SymbolRef::Class {
            owner: JvmBytes(b"p/Foo:Bar".to_vec()),
        },
        SymbolRef::Field {
            owner: JvmBytes(b"p/Target".to_vec()),
            name: JvmBytes(b"f".to_vec()),
            descriptor: JvmBytes(b"I".to_vec()),
        },
        SymbolRef::Method {
            owner: JvmBytes(b"p/Target".to_vec()),
            name: JvmBytes(b"m".to_vec()),
            descriptor: JvmBytes(b"(Lp/Foo:Bar;)V".to_vec()),
        },
        SymbolRef::Method {
            owner: JvmBytes(b"p/Host".to_vec()),
            name: JvmBytes(b"enclosing".to_vec()),
            descriptor: JvmBytes(b"(I)V".to_vec()),
        },
        SymbolRef::Method {
            owner: JvmBytes(Vec::new()),
            name: JvmBytes(b"dynVal".to_vec()),
            descriptor: JvmBytes(b"I".to_vec()),
        },
        SymbolRef::Method {
            owner: JvmBytes(Vec::new()),
            name: JvmBytes(b"dynCall".to_vec()),
            descriptor: JvmBytes(b"(I)V".to_vec()),
        },
    ];
    for sym in &symbols {
        assert!(
            !index.may_mention_symbol(&unrelated_loc, sym),
            "false positive on large-CP unrelated class for symbol {sym:?}"
        );
        let req = QueryRequest {
            relation: QueryRelation::MentionsSymbol,
            target: QueryTarget::Symbol { value: sym.clone() },
            physical: PhysicalView {
                snapshot: snapshot.id().clone(),
                scope: PhysicalScope::SnapshotAll,
            },
            consumers: consumers.clone(),
            max_items: 0,
            cursor: None,
        };
        let mut unfiltered_budget = Budget::new(wide_limits());
        let unfiltered = execute_with_read_mode_and_prefilter(
            &snapshot,
            &req,
            EntryReadMode::Direct,
            &mut unfiltered_budget,
            &mut |_| true,
        )
        .expect("unfiltered symbol scan");
        assert!(!unfiltered.items.is_empty(), "expected hits for {sym:?}");

        let mut filtered_budget = Budget::new(wide_limits());
        let filtered = execute_with_read_mode_and_prefilter(
            &snapshot,
            &req,
            EntryReadMode::Direct,
            &mut filtered_budget,
            &mut |loc| index.may_mention_symbol(loc, sym),
        )
        .expect("filtered symbol scan");
        assert_eq!(
            filtered.items, unfiltered.items,
            "symbol mismatch for {sym:?}"
        );
        assert!(filtered_budget.usage().entry_bytes < unfiltered_budget.usage().entry_bytes);
    }

    // 3. Differential checks for `MemberShape` filter (NO single-Utf8 fallback).
    for (name, desc) in [
        (b"f".as_slice(), b"I".as_slice()),
        (b"m".as_slice(), b"(Lp/Foo:Bar;)V".as_slice()),
        (b"enclosing".as_slice(), b"(I)V".as_slice()),
        (b"dynCall".as_slice(), b"(I)V".as_slice()),
        (b"dynVal".as_slice(), b"I".as_slice()),
    ] {
        assert!(
            !index.may_mention_member_shape(&unrelated_loc, name, desc),
            "false positive on large-CP unrelated class for member shape ({:?}, {:?})",
            String::from_utf8_lossy(name),
            String::from_utf8_lossy(desc)
        );
        let mut unfiltered_budget = Budget::new(wide_limits());
        let unfiltered = scan_candidates_with_read_mode_and_prefilter(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &consumers,
            CandidateFilter::MemberShape {
                name: JvmBytes(name.to_vec()),
                descriptor: JvmBytes(desc.to_vec()),
            },
            0,
            EntryReadMode::Direct,
            &mut unfiltered_budget,
            &mut |_| true,
        )
        .expect("unfiltered member_shape scan");
        assert!(!unfiltered.items.is_empty());

        let mut filtered_budget = Budget::new(wide_limits());
        let filtered = scan_candidates_with_read_mode_and_prefilter(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &consumers,
            CandidateFilter::MemberShape {
                name: JvmBytes(name.to_vec()),
                descriptor: JvmBytes(desc.to_vec()),
            },
            0,
            EntryReadMode::Direct,
            &mut filtered_budget,
            &mut |loc| index.may_mention_member_shape(loc, name, desc),
        )
        .expect("filtered member_shape scan");
        assert_eq!(filtered.items, unfiltered.items);
        assert!(filtered_budget.usage().entry_bytes < unfiltered_budget.usage().entry_bytes);
    }

    // Also verify NO single-Utf8 fallback on `may_mention_member_shape`:
    // `"f"` and `"(Lp/Foo:Bar;)V"` both exist separately in `RichConsumer`'s CP,
    // but NOT paired as a `NameAndType`, so `may_mention_member_shape("f", "(Lp/Foo:Bar;)V")` is `false`.
    let rich_loc = inventory
        .declarations
        .iter()
        .find(|d| d.declaration.this_class.raw().0 == b"p/RichConsumer")
        .expect("rich class")
        .definition
        .location
        .clone();
    assert!(!index.may_mention_member_shape(&rich_loc, b"f", b"(Lp/Foo:Bar;)V"));

    // 4. Differential check for `SignaturePolymorphic` filter.
    let mh_owner = b"java/lang/invoke/MethodHandle";
    let mh_name = b"invoke";
    assert!(!index.may_mention_owner_member(&unrelated_loc, mh_owner, mh_name));
    let mut unfiltered_budget = Budget::new(wide_limits());
    let unfiltered = scan_candidates_with_read_mode_and_prefilter(
        &snapshot,
        &PhysicalScope::SnapshotAll,
        &consumers,
        CandidateFilter::SignaturePolymorphic {
            owner: JvmBytes(mh_owner.to_vec()),
            name: JvmBytes(mh_name.to_vec()),
        },
        0,
        EntryReadMode::Direct,
        &mut unfiltered_budget,
        &mut |_| true,
    )
    .expect("unfiltered sig-poly scan");
    assert!(!unfiltered.items.is_empty());

    let mut filtered_budget = Budget::new(wide_limits());
    let filtered = scan_candidates_with_read_mode_and_prefilter(
        &snapshot,
        &PhysicalScope::SnapshotAll,
        &consumers,
        CandidateFilter::SignaturePolymorphic {
            owner: JvmBytes(mh_owner.to_vec()),
            name: JvmBytes(mh_name.to_vec()),
        },
        0,
        EntryReadMode::Direct,
        &mut filtered_budget,
        &mut |loc| index.may_mention_owner_member(loc, mh_owner, mh_name),
    )
    .expect("filtered sig-poly scan");
    assert_eq!(filtered.items, unfiltered.items);
    assert!(filtered_budget.usage().entry_bytes < unfiltered_budget.usage().entry_bytes);
}
