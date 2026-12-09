//! Unit-level proofs of the constructor/predicate declaration's common-type contract.
//!
//! Verification level: **unit**. Every test calls
//! [`super::constructor_predicate_local_type`] directly on pipeline artifacts (IR, SSA,
//! operations, slot uses) of real fixture classes; none of them asserts recovered end-to-end
//! source. The type mutations are constant-pool rewrites of the cf08 `NotIndexedLoop` fixture —
//! the same four-write bytecode with a different constructed class — because the Region
//! certificate still pins the `File` family by design, so a non-`File` loop does not recover
//! end-to-end; the hand-built [`Region::Loop`] in the mutation tests supplies exactly the
//! ownership fact the function under test consumes, while the IR-side facts stay the real
//! pipeline's.

use super::*;

const CONSTRUCTOR_PREDICATE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/cf08-constructor-predicate/cf08/NotIndexedLoop.class"
);

/// The two stores the fixture's IR assertions pin: the `File(String)` construction's store and
/// the array element's store of the shared local. The bytecode never changes under the
/// constant-pool patches, so these BCIs are the same for every patched class.
const CONSTRUCTOR_STORE_BCI: u32 = 34;
const ELEMENT_STORE_BCI: u32 = 42;

struct PredicateContext {
    analysis: jarde_jvm::method_ir::MethodIrAnalysis,
    regions: Vec<Region>,
    reuse: reuse::Plan,
}

/// The pipeline prefix the predicate reads: IR analysis, the region tree and the reuse plan.
/// The declaration plan is deliberately absent — the tests call the declaration predicate
/// itself, not the plan that would call it.
fn predicate_context(class: &[u8], name: &str, descriptor: &str) -> PredicateContext {
    let (analysis, _) = analyze_test_method(class, name, descriptor, 8);
    let ir = analysis.ir();
    let declaration = ir.declaration().expect("fixture method declaration");
    let canonical = ir.canonical().expect("fixture canonical CFG");
    let ssa = ir.ssa().expect("fixture SSA");
    let code = ir.code().expect("fixture bytecode facts");
    let operations = Operations::of(code, ir.constant_pool());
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
            chains: &crate::concat::Plan::empty(),
            sites: &crate::init::Sites::empty(),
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
    PredicateContext {
        analysis,
        regions,
        reuse,
    }
}

/// Re-serializes the class with every constant-pool `Utf8` entry rewritten: with `whole_only`,
/// entries whose whole content equals `from` become `to` exactly; otherwise each occurrence of
/// `from` inside any entry becomes `to`. Entries are referenced by index and every structure
/// after the pool carries its own length, so only the pool's own bytes shift.
fn patched_constant_pool(class: &[u8], from: &[u8], to: &[u8], whole_only: bool) -> Vec<u8> {
    assert_eq!(&class[..4], &[0xCA, 0xFE, 0xBA, 0xBE], "class magic");
    let count = u16::from_be_bytes([class[8], class[9]]);
    let mut offset = 10;
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut index = 1u16;
    while index < count {
        let tag = class[offset];
        let (payload, slots) = match tag {
            0x01 => {
                let length = u16::from_be_bytes([class[offset + 1], class[offset + 2]]) as usize;
                let start = offset + 1;
                let end = start + 2 + length;
                let content = &class[start + 2..end];
                if whole_only {
                    if content == from {
                        edits.push((start, end, to.to_vec()));
                    }
                } else {
                    let replaced = replace_all_bytes(content, from, to);
                    if replaced != content {
                        edits.push((start, end, replaced));
                    }
                }
                (2 + length, 1u16)
            }
            0x03 | 0x04 => (4, 1),
            0x05 | 0x06 => (8, 2),
            0x07 | 0x08 | 0x10 | 0x13 | 0x14 => (2, 1),
            0x09 | 0x0a | 0x0b | 0x0c | 0x11 | 0x12 => (4, 1),
            0x0f => (3, 1),
            other => panic!("unhandled constant-pool tag {other:#04x}"),
        };
        offset += 1 + payload;
        index += slots;
    }
    let pool_end = offset;
    let mut out = class[..10].to_vec();
    let mut cursor = 10;
    for (start, end, replacement) in edits {
        out.extend_from_slice(&class[cursor..start]);
        out.extend_from_slice(&(replacement.len() as u16).to_be_bytes());
        out.extend_from_slice(&replacement);
        cursor = end;
    }
    out.extend_from_slice(&class[cursor..pool_end]);
    out.extend_from_slice(&class[pool_end..]);
    out
}

/// Every occurrence of `from` in `content`, replaced with `to`. The names patched here are
/// ASCII class names and descriptors, so a byte-level scan cannot split another entry's code
/// points.
fn replace_all_bytes(content: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len());
    let mut rest = content;
    while let Some(at) = rest.windows(from.len()).position(|window| window == from) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(to);
        rest = &rest[at + from.len()..];
    }
    out.extend_from_slice(rest);
    out
}

/// The two proof blocks of the shared local, read from the real SSA.
fn proof_blocks(ssa: &SsaTable, uses: &[SlotUse]) -> (CanonicalBlockId, CanonicalBlockId) {
    let block_of = |bci: u32| {
        let use_ = uses
            .iter()
            .find(|use_| use_.bci == bci)
            .unwrap_or_else(|| panic!("the store at BCI {bci} is one of the local's writes"));
        let Definition::Instruction { block, .. } = ssa.value(use_.written.expect("a write")).def()
        else {
            panic!("the store at BCI {bci} has an instruction definition");
        };
        block.clone()
    };
    (block_of(CONSTRUCTOR_STORE_BCI), block_of(ELEMENT_STORE_BCI))
}

/// The certified endless loop the function's ownership condition consumes, built over the two
/// real proof blocks.
fn certified_loop(
    constructor_block: &CanonicalBlockId,
    element_block: &CanonicalBlockId,
) -> Region {
    Region::Loop {
        header: constructor_block.clone(),
        tests: Vec::new(),
        test_operator: None,
        form: LoopForm::Endless,
        for_header: None,
        body: vec![Region::Straight {
            blocks: vec![constructor_block.clone(), element_block.clone()],
        }],
        exit: Some(constructor_block.clone()),
        gateway_origins: vec![0],
    }
}

#[test]
fn predicate_declares_the_common_type_the_real_certificate_names() {
    // Unit level: the pipeline artifacts of the untouched fixture feed the function directly;
    // the Region tree is the recovery pass's own, so the ownership fact is the real one too.
    let context = predicate_context(
        CONSTRUCTOR_PREDICATE,
        "test",
        "([Ljava/io/File;)Ljava/io/File;",
    );
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("fixture SSA");
    let code = ir.code().expect("fixture bytecode facts");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let uses = slot_uses(ssa, &operations, &context.reuse, &paths, &BTreeSet::new());
    let (variable, uses) = uses
        .into_iter()
        .find(|(_, uses)| {
            let writes: Vec<u32> = uses
                .iter()
                .filter(|use_| use_.written.is_some())
                .map(|use_| use_.bci)
                .collect();
            writes.contains(&CONSTRUCTOR_STORE_BCI) && writes.contains(&ELEMENT_STORE_BCI)
        })
        .expect("the shared local has both typed writes");
    assert_eq!(
        uses.iter().filter(|use_| use_.written.is_some()).count(),
        4,
        "the shared local keeps the four-write census",
    );

    let file = Type::Reference("java.io.File".into());
    let mut budget = child_array_test_budget();
    assert_eq!(
        constructor_predicate_local_type(
            &variable,
            &uses,
            &context.regions,
            ssa,
            &operations,
            Some(&file),
            &mut budget,
        )
        .expect("the proof completes without a stop"),
        Some(file),
    );

    // A method that returns anything else refuses the same proven common type.
    let mut budget = child_array_test_budget();
    assert_eq!(
        constructor_predicate_local_type(
            &variable,
            &uses,
            &context.regions,
            ssa,
            &operations,
            Some(&Type::Reference("java.lang.String".into())),
            &mut budget,
        )
        .expect("the refusal completes without a stop"),
        None,
    );
}

#[test]
fn predicate_declares_any_common_named_reference_the_writes_prove() {
    // Unit level, constant-pool mutation: the whole fixture class is renamed
    // `java/io/File` → `java/net/URL`, so the constructed class and the array element both
    // prove `java.net.URL` while the bytecode keeps the same four-write shape. The region
    // certificate stays a `File` fact by design, so the ownership fact the function consumes is
    // the hand-built loop over the two real proof blocks.
    let class = patched_constant_pool(
        CONSTRUCTOR_PREDICATE,
        b"java/io/File",
        b"java/net/URL",
        false,
    );
    let context = predicate_context(&class, "test", "([Ljava/net/URL;)Ljava/net/URL;");
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("renamed fixture SSA");
    let code = ir.code().expect("renamed fixture bytecode facts");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let uses = slot_uses(ssa, &operations, &context.reuse, &paths, &BTreeSet::new());
    let (variable, uses) = uses
        .into_iter()
        .find(|(_, uses)| {
            let writes: Vec<u32> = uses
                .iter()
                .filter(|use_| use_.written.is_some())
                .map(|use_| use_.bci)
                .collect();
            writes.contains(&CONSTRUCTOR_STORE_BCI) && writes.contains(&ELEMENT_STORE_BCI)
        })
        .expect("the shared local has both typed writes");
    let (constructor_block, element_block) = proof_blocks(ssa, &uses);
    let regions = [certified_loop(&constructor_block, &element_block)];

    let url = Type::Reference("java.net.URL".into());
    let mut budget = child_array_test_budget();
    assert_eq!(
        constructor_predicate_local_type(
            &variable,
            &uses,
            &regions,
            ssa,
            &operations,
            Some(&url),
            &mut budget,
        )
        .expect("the proof completes without a stop"),
        Some(url),
    );

    // The same proven `java.net.URL` refuses a method that returns something else.
    let mut budget = child_array_test_budget();
    assert_eq!(
        constructor_predicate_local_type(
            &variable,
            &uses,
            &regions,
            ssa,
            &operations,
            Some(&Type::Reference("java.io.File".into())),
            &mut budget,
        )
        .expect("the refusal completes without a stop"),
        None,
    );
}

#[test]
fn predicate_refuses_disagreeing_constructor_and_element_proofs() {
    // Unit level, constant-pool mutation: only the class-name entries (whose whole content is
    // `java/io/File`) become `java/net/URL`, so the constructor proves `java.net.URL` while the
    // array's declared element stays `java.io.File`. Whatever the return type states, the two
    // named references disagree and nothing is declared.
    let class = patched_constant_pool(
        CONSTRUCTOR_PREDICATE,
        b"java/io/File",
        b"java/net/URL",
        true,
    );
    let context = predicate_context(&class, "test", "([Ljava/io/File;)Ljava/io/File;");
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("renamed fixture SSA");
    let code = ir.code().expect("renamed fixture bytecode facts");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let uses = slot_uses(ssa, &operations, &context.reuse, &paths, &BTreeSet::new());
    let (variable, uses) = uses
        .into_iter()
        .find(|(_, uses)| {
            let writes: Vec<u32> = uses
                .iter()
                .filter(|use_| use_.written.is_some())
                .map(|use_| use_.bci)
                .collect();
            writes.contains(&CONSTRUCTOR_STORE_BCI) && writes.contains(&ELEMENT_STORE_BCI)
        })
        .expect("the shared local has both typed writes");

    let mut budget = child_array_test_budget();
    assert_eq!(
        constructor_predicate_local_type(
            &variable,
            &uses,
            &context.regions,
            ssa,
            &operations,
            Some(&Type::Reference("java.net.URL".into())),
            &mut budget,
        )
        .expect("the refusal completes without a stop"),
        None,
    );
}

#[test]
fn predicate_refuses_a_constructor_write_that_names_nothing() {
    // Unit level, assembled IR slice over the untouched fixture: the element store's output is
    // the one write whose frame the pass leaves as an unknown reference — the very value
    // `value_type` spells as the `Object` fallback. Pairing that written value with the
    // constructor call's result as the stored value passes the whole write census (the written
    // value is the store's own output at the same BCI, and the stored value's producer is the
    // `File(String)` `invokespecial`), so the refusal below is the fallback guard's own: an
    // unknown-reference frame proves no common type, whatever the constructor call was.
    let context = predicate_context(
        CONSTRUCTOR_PREDICATE,
        "test",
        "([Ljava/io/File;)Ljava/io/File;",
    );
    let ir = context.analysis.ir();
    let ssa = ir.ssa().expect("fixture SSA");
    let code = ir.code().expect("fixture bytecode facts");
    let operations = Operations::of(code, ir.constant_pool());
    let paths = region_paths(&context.regions);
    let uses = slot_uses(ssa, &operations, &context.reuse, &paths, &BTreeSet::new());
    let (variable, uses) = uses
        .into_iter()
        .find(|(_, uses)| {
            let writes: Vec<u32> = uses
                .iter()
                .filter(|use_| use_.written.is_some())
                .map(|use_| use_.bci)
                .collect();
            writes.contains(&CONSTRUCTOR_STORE_BCI) && writes.contains(&ELEMENT_STORE_BCI)
        })
        .expect("the shared local has both typed writes");
    let element_written = uses
        .iter()
        .find(|use_| use_.bci == ELEMENT_STORE_BCI)
        .and_then(|use_| use_.written)
        .expect("the element store writes");
    assert!(
        matches!(
            ssa.value(element_written).ty(),
            Value::Ref(RefType::Unknown)
        ),
        "the aaload write is the frame pass's unknown reference: {:?}",
        ssa.value(element_written).ty()
    );
    let constructor_stored = uses
        .iter()
        .find(|use_| use_.bci == CONSTRUCTOR_STORE_BCI)
        .and_then(|use_| use_.stored)
        .expect("the construction's store reads the constructed value");
    let assembled: Vec<SlotUse> = uses
        .iter()
        .map(|use_| {
            if use_.bci == ELEMENT_STORE_BCI {
                SlotUse {
                    path: use_.path.clone(),
                    bci: use_.bci,
                    read: None,
                    written: use_.written,
                    stored: Some(constructor_stored),
                }
            } else {
                use_.clone()
            }
        })
        .collect();

    let mut budget = child_array_test_budget();
    assert_eq!(
        constructor_predicate_local_type(
            &variable,
            &assembled,
            &context.regions,
            ssa,
            &operations,
            Some(&Type::Reference("java.io.File".into())),
            &mut budget,
        )
        .expect("the refusal completes without a stop"),
        None,
    );
}
