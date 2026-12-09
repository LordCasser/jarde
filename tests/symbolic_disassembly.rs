//! End-to-end tests for symbolic method bytecode disassembly across `Engine` and `jarde-reader`.

use jarde::{
    ArtifactInput, Budget, BudgetDimension, BytecodeStop, ClassContentItem, ClassNameQuery,
    ClassRef, ClassTarget, CoverageState, Engine, Error, ExecutionReport, JvmBytes, Limits,
    MethodDisassemblyReport, MethodSelector, OperationOutcome, PhysicalScope, SymbolicCpRef,
    SymbolicCpTarget, SymbolicOperand, TerminationReason, task_budget, task_limits,
};
use std::path::PathBuf;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc >>= 1;
            crc ^= 0xedb8_8320 & mask;
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in entries {
        let offset = u32::try_from(output.len()).expect("fixture archive fits u32");
        let crc = crc32(data);
        let size = u32::try_from(data.len()).expect("fixture entry fits u32");
        let name_len = u16::try_from(name.len()).expect("fixture name fits u16");
        output.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        output.extend_from_slice(&20_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&crc.to_le_bytes());
        output.extend_from_slice(&size.to_le_bytes());
        output.extend_from_slice(&size.to_le_bytes());
        output.extend_from_slice(&name_len.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(name);
        output.extend_from_slice(data);

        directory.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        directory.extend_from_slice(&20_u16.to_le_bytes());
        directory.extend_from_slice(&20_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&crc.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&name_len.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u32.to_le_bytes());
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name);
    }
    let dir_offset = u32::try_from(output.len()).expect("directory offset fits u32");
    let dir_size = u32::try_from(directory.len()).expect("directory size fits u32");
    let count = u16::try_from(entries.len()).expect("entry count fits u16");
    output.extend_from_slice(&directory);
    output.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&dir_size.to_le_bytes());
    output.extend_from_slice(&dir_offset.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output
}

struct ClassBuilder {
    major: u16,
    cp: Vec<Vec<u8>>,
    next_slot: u16,
    this_class: u16,
    super_class: u16,
    methods: Vec<Vec<u8>>,
    class_attrs: Vec<Vec<u8>>,
}

impl ClassBuilder {
    fn new(major: u16, this_name: &[u8]) -> Self {
        let mut b = Self {
            major,
            cp: Vec::new(),
            next_slot: 1,
            this_class: 0,
            super_class: 0,
            methods: Vec::new(),
            class_attrs: Vec::new(),
        };
        let t = b.add_utf8(this_name);
        b.this_class = b.add_class(t);
        let o = b.add_utf8(b"java/lang/Object");
        b.super_class = b.add_class(o);
        b
    }

    fn push_cp(&mut self, entry: Vec<u8>, wide: bool) -> u16 {
        let idx = self.next_slot;
        self.cp.push(entry);
        self.next_slot += if wide { 2 } else { 1 };
        idx
    }

    fn add_utf8(&mut self, bytes: &[u8]) -> u16 {
        let mut e = Vec::with_capacity(3 + bytes.len());
        e.push(1);
        e.extend_from_slice(&u16::try_from(bytes.len()).unwrap().to_be_bytes());
        e.extend_from_slice(bytes);
        self.push_cp(e, false)
    }

    fn add_class(&mut self, name_index: u16) -> u16 {
        let mut e = vec![7];
        e.extend_from_slice(&name_index.to_be_bytes());
        self.push_cp(e, false)
    }

    fn add_string(&mut self, utf8_index: u16) -> u16 {
        let mut e = vec![8];
        e.extend_from_slice(&utf8_index.to_be_bytes());
        self.push_cp(e, false)
    }

    fn add_method_handle(&mut self, ref_kind: u8, ref_index: u16) -> u16 {
        let mut e = vec![15, ref_kind];
        e.extend_from_slice(&ref_index.to_be_bytes());
        self.push_cp(e, false)
    }

    fn add_class_attribute(&mut self, name: &[u8], payload: &[u8]) {
        let idx = self.add_utf8(name);
        let mut attr = Vec::with_capacity(6 + payload.len());
        attr.extend_from_slice(&idx.to_be_bytes());
        attr.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        attr.extend_from_slice(payload);
        self.class_attrs.push(attr);
    }

    #[allow(clippy::type_complexity)]
    fn add_method(
        &mut self,
        access_flags: u16,
        name: &[u8],
        descriptor: &[u8],
        code: Option<(
            &[u8],
            u16,
            u16,
            &[(u16, u16, u16, u16)],
            &[(u16, u16, &[u8], &[u8], u16)],
        )>,
    ) {
        let name_idx = self.add_utf8(name);
        let desc_idx = self.add_utf8(descriptor);
        let mut attrs = Vec::new();
        if let Some((code_bytes, max_stack, max_locals, handlers, lvt)) = code {
            let code_name = self.add_utf8(b"Code");
            let mut lvt_attr = Vec::new();
            if !lvt.is_empty() {
                let lvt_name = self.add_utf8(b"LocalVariableTable");
                let mut body = Vec::new();
                body.extend_from_slice(&u16::try_from(lvt.len()).unwrap().to_be_bytes());
                for &(start_pc, len, vn, vd, slot) in lvt {
                    let vn_i = self.add_utf8(vn);
                    let vd_i = self.add_utf8(vd);
                    body.extend_from_slice(&start_pc.to_be_bytes());
                    body.extend_from_slice(&len.to_be_bytes());
                    body.extend_from_slice(&vn_i.to_be_bytes());
                    body.extend_from_slice(&vd_i.to_be_bytes());
                    body.extend_from_slice(&slot.to_be_bytes());
                }
                lvt_attr.extend_from_slice(&lvt_name.to_be_bytes());
                lvt_attr.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
                lvt_attr.extend_from_slice(&body);
            }
            let mut body = Vec::new();
            body.extend_from_slice(&max_stack.to_be_bytes());
            body.extend_from_slice(&max_locals.to_be_bytes());
            body.extend_from_slice(&u32::try_from(code_bytes.len()).unwrap().to_be_bytes());
            body.extend_from_slice(code_bytes);
            body.extend_from_slice(&u16::try_from(handlers.len()).unwrap().to_be_bytes());
            for &(s, e, h, c) in handlers {
                body.extend_from_slice(&s.to_be_bytes());
                body.extend_from_slice(&e.to_be_bytes());
                body.extend_from_slice(&h.to_be_bytes());
                body.extend_from_slice(&c.to_be_bytes());
            }
            if lvt_attr.is_empty() {
                body.extend_from_slice(&0u16.to_be_bytes());
            } else {
                body.extend_from_slice(&1u16.to_be_bytes());
                body.extend_from_slice(&lvt_attr);
            }
            let mut attr = Vec::new();
            attr.extend_from_slice(&code_name.to_be_bytes());
            attr.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
            attr.extend_from_slice(&body);
            attrs.push(attr);
        }
        let mut m = Vec::new();
        m.extend_from_slice(&access_flags.to_be_bytes());
        m.extend_from_slice(&name_idx.to_be_bytes());
        m.extend_from_slice(&desc_idx.to_be_bytes());
        m.extend_from_slice(&u16::try_from(attrs.len()).unwrap().to_be_bytes());
        for a in attrs {
            m.extend_from_slice(&a);
        }
        self.methods.push(m);
    }

    fn build(self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xcafebabe_u32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&self.major.to_be_bytes());
        out.extend_from_slice(&self.next_slot.to_be_bytes());
        for e in self.cp {
            out.extend_from_slice(&e);
        }
        out.extend_from_slice(&0x0021u16.to_be_bytes());
        out.extend_from_slice(&self.this_class.to_be_bytes());
        out.extend_from_slice(&self.super_class.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(self.methods.len()).unwrap().to_be_bytes());
        for m in self.methods {
            out.extend_from_slice(&m);
        }
        out.extend_from_slice(&u16::try_from(self.class_attrs.len()).unwrap().to_be_bytes());
        for a in self.class_attrs {
            out.extend_from_slice(&a);
        }
        out
    }
}

fn generous_budget() -> Budget {
    task_budget(&[]).expect("default task budget")
}

#[test]
fn disassemble_target_method_uses_intermediate_accounting_on_standalone_and_jar() {
    let mut b = ClassBuilder::new(52, b"demo/TargetSample");
    // Big unrelated attribute must NOT be billed to AttributeBytes.
    b.add_class_attribute(b"UnrelatedMeta", &[0x55; 8192]);
    let self_mh = b.next_slot;
    b.add_method_handle(6, self_mh);
    let bad_utf8 = b.add_utf8(&[0xc0, 0x80, 0xed, 0xa0, 0x80, b'k']);
    let bad_str = b.add_string(bad_utf8);
    let code = [0x12, self_mh as u8, 0x12, bad_str as u8, 0x57, 0x57, 0xb1];
    b.add_method(0x0009, b"work", b"()V", Some((&code, 4, 1, &[], &[])));
    let class_bytes = b.build();

    let engine = Engine::new();
    let selector = MethodSelector {
        name: JvmBytes(b"work".to_vec()),
        descriptor: JvmBytes(b"()V".to_vec()),
    };

    // 1. Standalone CLASS snapshot
    let standalone = engine
        .open(
            ArtifactInput::bytes(class_bytes.clone()),
            &mut generous_budget(),
        )
        .unwrap();
    let mut b_root = generous_budget();
    let root_report = engine
        .disassemble_target_method(
            &standalone,
            ClassTarget::Root,
            selector.clone(),
            &mut b_root,
        )
        .unwrap();
    assert!(matches!(
        root_report.disassembly.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_eq!(
        root_report.coverage.artifact_structural.state,
        CoverageState::CompleteWithinSchema
    );
    // Intermediate accounting: OutputBytes equals ONLY rendered disassembly text (NOT raw .class bytes!)
    assert_eq!(
        b_root.usage().output_bytes,
        root_report.disassembly.text.len() as u64
    );
    assert!(
        b_root.usage().output_bytes < class_bytes.len() as u64,
        "raw 8KiB class bytes must not be billed to OutputBytes"
    );
    assert_eq!(b_root.usage().class_bytes, class_bytes.len() as u64);
    assert!(
        b_root.usage().attribute_bytes < 1024,
        "unrelated 8KiB class attribute must not be billed to AttributeBytes"
    );
    assert_eq!(b_root.usage().ir_items, 0);
    assert_eq!(b_root.usage().ir_edges, 0);
    assert_eq!(b_root.usage().analysis_steps, 0);
    assert_eq!(b_root.usage().normalization_clones, 0);
    assert_eq!(
        root_report.disassembly.instructions[0].operand,
        Some(SymbolicOperand::ConstantPool {
            cp_index: self_mh,
            symbol: Some(SymbolicCpRef::MethodHandle {
                reference_kind: 6,
                reference_index: self_mh,
                target: Some(Box::new(SymbolicCpTarget::Raw { tag: 15 })),
            }),
        })
    );

    // 2. ZIP/JAR snapshot entry
    let jar_bytes = build_stored_zip(&[(b"demo/TargetSample.class", &class_bytes)]);
    let jar = engine
        .open(ArtifactInput::bytes(jar_bytes), &mut generous_budget())
        .unwrap();
    let entries = engine.enumerate(&jar, &mut generous_budget()).unwrap();
    let entry = entries
        .entries
        .iter()
        .find(|e| e.id.raw_name.0 == b"demo/TargetSample.class")
        .unwrap();
    let mut b_entry = generous_budget();
    let entry_report = engine
        .disassemble_target_method(&jar, ClassTarget::Entry(entry), selector, &mut b_entry)
        .unwrap();
    assert_eq!(
        b_entry.usage().output_bytes,
        entry_report.disassembly.text.len() as u64
    );
    assert_eq!(b_entry.usage().class_bytes, class_bytes.len() as u64);
    assert_eq!(entry_report.disassembly.text, root_report.disassembly.text);
}

#[test]
fn disassemble_method_avoids_double_charging_class_bytes_and_handles_ambiguity() {
    let mut b1 = ClassBuilder::new(52, b"demo/Calc");
    // Two overloads of `compute`: (I)I and (Ljava/lang/String;)I
    b1.add_method(
        0x0009,
        b"compute",
        b"(I)I",
        Some((
            &[0x1a, 0x04, 0x60, 0xac],
            2,
            1,
            &[],
            &[(0, 4, b"x", b"I", 0)],
        )),
    );
    b1.add_method(
        0x0009,
        b"compute",
        b"(Ljava/lang/String;)I",
        Some((&[0x03, 0xac], 1, 1, &[], &[])),
    );
    b1.add_method(0x0401, b"absOp", b"()V", None);
    b1.add_method(0x0101, b"natOp", b"()V", None);
    let calc_bytes = b1.build();

    let single_jar = build_stored_zip(&[(b"demo/Calc.class", &calc_bytes)]);
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(single_jar), &mut generous_budget())
        .unwrap();

    // 1. Exact 1x ClassBytes budget succeeds (proves zero ClassBytes double-charge).
    let exact_limits = Limits {
        class_bytes: calc_bytes.len() as u64,
        ..task_limits(&[]).unwrap()
    };
    let mut exact_budget = Budget::new(exact_limits);
    let outcome = engine
        .disassemble_method(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::dotted("demo.Calc"),
            },
            &JvmBytes(b"compute".to_vec()),
            Some(&JvmBytes(b"(I)I".to_vec())),
            &mut exact_budget,
        )
        .unwrap();
    let OperationOutcome::Performed(report) = outcome else {
        panic!("expected Performed, got {outcome:?}");
    };
    assert_eq!(exact_budget.usage().class_bytes, calc_bytes.len() as u64);
    assert_eq!(exact_budget.usage().method_bodies, 1);
    assert_eq!(exact_budget.usage().ir_items, 0);
    assert_eq!(report.instructions.len(), 4);
    assert!(report.text.contains("iload_0 // x"));
    assert!(report.text.contains("iadd"));
    // JSON round-trip of MethodDisassemblyReport
    let json = serde_json::to_string(&report).unwrap();
    let roundtrip: MethodDisassemblyReport = serde_json::from_str(&json).unwrap();
    assert_eq!(roundtrip, report);

    // 2. ClassRef::Definition also obeys exact 1x ClassBytes budget.
    let mut def_budget = Budget::new(Limits {
        class_bytes: calc_bytes.len() as u64,
        ..task_limits(&[]).unwrap()
    });
    let by_def = engine
        .disassemble_method(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Definition {
                definition: report.class.clone(),
            },
            &JvmBytes(b"compute".to_vec()),
            Some(&JvmBytes(b"(I)I".to_vec())),
            &mut def_budget,
        )
        .unwrap();
    assert!(matches!(by_def, OperationOutcome::Performed(_)));
    assert_eq!(def_budget.usage().class_bytes, calc_bytes.len() as u64);

    // 3. Overloaded method without descriptor -> OperationOutcome::Ambiguous (0 MethodBodies charged)
    let mut ov_budget = generous_budget();
    let ambiguous_overload = engine
        .disassemble_method(
            &snapshot,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::internal("demo/Calc"),
            },
            &JvmBytes(b"compute".to_vec()),
            None,
            &mut ov_budget,
        )
        .unwrap();
    match ambiguous_overload {
        OperationOutcome::Ambiguous(candidates) => {
            assert_eq!(candidates.candidates.len(), 2);
            assert!(
                candidates
                    .candidates
                    .iter()
                    .all(|item| matches!(item, ClassContentItem::Method(_)))
            );
        }
        other => panic!("expected Ambiguous for overloaded method, got {other:?}"),
    }
    assert_eq!(ov_budget.usage().method_bodies, 0);

    // 4. abstract / native methods -> explicit classfile_method_has_no_code, 0 MethodBodies charged
    for no_code_name in [b"absOp".as_slice(), b"natOp".as_slice()] {
        let mut nc_budget = generous_budget();
        let err = engine
            .disassemble_method(
                &snapshot,
                &PhysicalScope::SnapshotAll,
                &ClassRef::Name {
                    class: ClassNameQuery::internal("demo/Calc"),
                },
                &JvmBytes(no_code_name.to_vec()),
                Some(&JvmBytes(b"()V".to_vec())),
                &mut nc_budget,
            )
            .expect_err("no-code method must fail");
        assert!(matches!(
            err,
            Error::Unsupported { ref code, .. } if code == "classfile_method_has_no_code"
        ));
        assert_eq!(nc_budget.usage().method_bodies, 0);
    }

    // 5. Multiple physical definitions declaring same class name -> OperationOutcome::Ambiguous
    let dup_jar = build_stored_zip(&[
        (b"demo/Calc.class", &calc_bytes),
        (b"WEB-INF/classes/demo/Calc.class", &calc_bytes),
    ]);
    let dup_snap = engine
        .open(ArtifactInput::bytes(dup_jar), &mut generous_budget())
        .unwrap();
    let mut dup_budget = generous_budget();
    let dup_outcome = engine
        .disassemble_method(
            &dup_snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::internal("demo/Calc"),
            },
            &JvmBytes(b"compute".to_vec()),
            Some(&JvmBytes(b"(I)I".to_vec())),
            &mut dup_budget,
        )
        .unwrap();
    match dup_outcome {
        OperationOutcome::Ambiguous(candidates) => {
            assert_eq!(candidates.candidates.len(), 2);
            assert!(
                candidates
                    .candidates
                    .iter()
                    .all(|item| matches!(item, ClassContentItem::ClassDeclaration(_)))
            );
        }
        other => panic!("expected Ambiguous for duplicate classes, got {other:?}"),
    }
    assert_eq!(dup_budget.usage().method_bodies, 0);
}

#[test]
fn disassemble_method_returns_incomplete_when_member_table_stops() {
    let mut b = ClassBuilder::new(52, b"demo/TruncatedMembers");
    b.add_method(
        0x0009,
        b"first",
        b"()V",
        Some((&[0x00, 0xb1], 1, 1, &[], &[])),
    );
    // Append a second method record with an out-of-bounds name_index (0xffff) so
    // `class_member_facts` records `first` cleanly and stops at method index 1 with
    // `MemberTableStop { phase: Methods, index: 1, .. }`.
    let mut damaged_method = Vec::new();
    damaged_method.extend_from_slice(&0x0009u16.to_be_bytes());
    damaged_method.extend_from_slice(&0xffffu16.to_be_bytes()); // invalid name_index
    damaged_method.extend_from_slice(&0xffffu16.to_be_bytes()); // invalid descriptor_index
    damaged_method.extend_from_slice(&0u16.to_be_bytes()); // attributes_count
    b.methods.push(damaged_method);
    let bytes = b.build();

    let engine = Engine::new();
    let snap = engine
        .open(ArtifactInput::bytes(bytes), &mut generous_budget())
        .unwrap();
    let listing = engine
        .list_class_declarations(&snap, &PhysicalScope::SnapshotAll, &mut generous_budget())
        .unwrap();
    let definition = listing.items[0].definition.clone();

    let not_reached = engine
        .disassemble_method(
            &snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Definition {
                definition: definition.clone(),
            },
            &JvmBytes(b"second".to_vec()),
            Some(&JvmBytes(b"()V".to_vec())),
            &mut generous_budget(),
        )
        .unwrap();
    assert!(
        matches!(not_reached, OperationOutcome::Incomplete(_)),
        "method past truncated member table must return Incomplete, got {not_reached:?}"
    );

    // Asking for `first` without descriptor when member table stopped must also be Incomplete
    // (cannot rule out another overload of `first` past the stop).
    let unconfirmed_overload = engine
        .disassemble_method(
            &snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Definition { definition },
            &JvmBytes(b"first".to_vec()),
            None,
            &mut generous_budget(),
        )
        .unwrap();
    assert!(
        matches!(unconfirmed_overload, OperationOutcome::Incomplete(_)),
        "name-only lookup on truncated member table must return Incomplete, got {unconfirmed_overload:?}"
    );
}

#[test]
fn disassemble_method_preserves_prefix_on_unknown_opcode_and_budget_stop() {
    let mut b = ClassBuilder::new(52, b"demo/Partial");
    b.add_method(
        0x0009,
        b"bad",
        b"()V",
        Some((&[0x00, 0x04, 0xfe, 0xb1], 2, 1, &[], &[])),
    );
    b.add_method(
        0x0009,
        b"ok",
        b"()V",
        Some((&[0x00, 0x00, 0x00, 0xb1], 1, 1, &[], &[])),
    );
    let bytes = b.build();

    let engine = Engine::new();
    let snap = engine
        .open(ArtifactInput::bytes(bytes), &mut generous_budget())
        .unwrap();

    // Unknown opcode 0xfe
    let out = engine
        .disassemble_method(
            &snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::internal("demo/Partial"),
            },
            &JvmBytes(b"bad".to_vec()),
            Some(&JvmBytes(b"()V".to_vec())),
            &mut generous_budget(),
        )
        .unwrap();
    let OperationOutcome::Performed(report) = out else {
        panic!("expected Performed with partial prefix");
    };
    assert_eq!(report.instructions.len(), 2);
    assert_eq!(
        report.coverage.artifact_structural.state,
        CoverageState::Partial
    );
    assert!(matches!(
        report.stopped_at,
        Some(BytecodeStop::Instructions { bci: 2, .. })
    ));
    assert!(matches!(
        report.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::Error { ref code },
            ..
        } if code == "classfile_instruction_decode"
    ));

    // Tight CodeBytes budget
    let mut budget = Budget::new(Limits {
        code_bytes: 2,
        ..task_limits(&[]).unwrap()
    });
    let out_budget = engine
        .disassemble_method(
            &snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::internal("demo/Partial"),
            },
            &JvmBytes(b"ok".to_vec()),
            Some(&JvmBytes(b"()V".to_vec())),
            &mut budget,
        )
        .unwrap();
    let OperationOutcome::Performed(report_budget) = out_budget else {
        panic!("expected Performed with budget-stopped prefix");
    };
    assert_eq!(report_budget.instructions.len(), 2);
    assert!(matches!(
        report_budget.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::CodeBytes
            },
            ..
        }
    ));
}

#[test]
fn disassemble_real_compiled_historical_fixture() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/historical/ecj-4.6.1/v52/HistoricalControlFlow.class");
    let engine = Engine::new();
    let snap = engine
        .open(ArtifactInput::Path(fixture), &mut generous_budget())
        .unwrap();
    let mut budget = generous_budget();
    let outcome = engine
        .disassemble_method(
            &snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::internal("HistoricalControlFlow"),
            },
            &JvmBytes(b"finallyPath".to_vec()),
            Some(&JvmBytes(b"(I)I".to_vec())),
            &mut budget,
        )
        .unwrap();
    let OperationOutcome::Performed(report) = outcome else {
        panic!("expected Performed on HistoricalControlFlow.finallyPath");
    };
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(!report.instructions.is_empty());
    assert!(!report.exception_handlers.is_empty());
    assert!(report.text.contains("exception_table:"));
    assert_eq!(budget.usage().ir_items, 0);
}
