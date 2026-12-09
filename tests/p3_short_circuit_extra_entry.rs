//! Java 8 public Engine regression for the two-test short-circuit extra-entry refusal.

use jarde::*;
use jarde_reader::classfile::{InstructionFact, MethodSelector, inspect_method_bytecode};
use std::collections::BTreeSet;
use std::fs;
use std::process::Command;

mod common;

use common::{ScratchDir, compile_java8, java_tool, open_snapshot, recover_class_source};

const AND_SOURCE: &str = r#"
public final class ExtraEntry {
    static boolean result;
    static int tail;
    static int prefixValue;

    static void assign(boolean extra, boolean first, boolean second) {
        result = extra ? true : first && second;
        tail++;
    }
}
"#;

const OR_VARIANT_SOURCE: &str = r#"
public final class RenamedEntry {
    static boolean answer;
    static int tailCount;
    static int prefixMark;

    static void update(boolean bypass, boolean left, boolean right) {
        prefixMark = 1;
        answer = bypass ? false : left || right;
        tailCount++;
    }
}
"#;

const RUNNER: &str = r#"
import java.lang.reflect.Field;
import java.lang.reflect.Method;

public final class Runner {
    public static void main(String[] args) throws Exception {
        Class<?> owner = Class.forName(args[0]);
        Method update = owner.getDeclaredMethod(args[1], boolean.class, boolean.class, boolean.class);
        Field result = owner.getDeclaredField(args[2]);
        Field tail = owner.getDeclaredField(args[3]);
        Field prefix = owner.getDeclaredField(args[4]);
        update.setAccessible(true);
        result.setAccessible(true);
        tail.setAccessible(true);
        prefix.setAccessible(true);
        boolean[] values = {false, true};
        for (boolean extra : values) for (boolean first : values) for (boolean second : values) {
            result.setBoolean(null, false);
            tail.setInt(null, 0);
            prefix.setInt(null, 0);
            update.invoke(null, extra, first, second);
            System.out.println(extra + "," + first + "," + second + ","
                    + result.getBoolean(null) + "," + tail.getInt(null) + ","
                    + prefix.getInt(null));
        }
    }
}
"#;

#[derive(Clone, Copy)]
enum Operator {
    And,
    Or,
}

#[derive(Clone, Copy)]
struct Case {
    class: &'static str,
    file: &'static str,
    source: &'static str,
    method: &'static str,
    field: &'static str,
    tail: &'static str,
    prefix: &'static str,
    prefix_value: u8,
    operator: Operator,
}

const CASES: [Case; 2] = [
    Case {
        class: "ExtraEntry",
        file: "ExtraEntry.java",
        source: AND_SOURCE,
        method: "assign",
        field: "result",
        tail: "tail",
        prefix: "prefixValue",
        prefix_value: 0,
        operator: Operator::And,
    },
    Case {
        class: "RenamedEntry",
        file: "RenamedEntry.java",
        source: OR_VARIANT_SOURCE,
        method: "update",
        field: "answer",
        tail: "tailCount",
        prefix: "prefixMark",
        prefix_value: 1,
        operator: Operator::Or,
    },
];

#[derive(Debug)]
struct Branch {
    from: u32,
    target: u32,
    opcode: u8,
}

struct MethodCode {
    instructions: Vec<InstructionFact>,
    branches: Vec<Branch>,
}

fn inspect(bytes: &[u8], method: &str) -> MethodCode {
    let code = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(method.as_bytes().to_vec()),
            descriptor: JvmBytes(b"(ZZZ)V".to_vec()),
        },
        &mut task_budget(&[]).expect("inspection budget"),
    )
    .expect("the Java method is inspectable");
    assert!(code.stopped_at.is_none());
    assert!(code.exception_handlers.is_empty());

    let branches = code
        .instructions
        .iter()
        .filter(|instruction| matches!(instruction.opcode, 0x99..=0xa7))
        .map(|instruction| {
            let at = instruction.operands_span.start as usize;
            let offset = i16::from_be_bytes([bytes[at], bytes[at + 1]]);
            Branch {
                from: instruction.bci,
                target: (instruction.bci as i32 + offset as i32) as u32,
                opcode: instruction.opcode,
            }
        })
        .collect();
    MethodCode {
        instructions: code.instructions,
        branches,
    }
}

fn at(code: &MethodCode, bci: u32) -> &InstructionFact {
    code.instructions
        .iter()
        .find(|instruction| instruction.bci == bci)
        .unwrap_or_else(|| panic!("no instruction at BCI {bci}"))
}

fn next(code: &MethodCode, bci: u32) -> &InstructionFact {
    let index = code
        .instructions
        .iter()
        .position(|instruction| instruction.bci == bci)
        .expect("instruction BCI exists");
    &code.instructions[index + 1]
}

fn constant(opcode: u8) -> Option<u8> {
    match opcode {
        0x03 => Some(0),
        0x04 => Some(1),
        _ => None,
    }
}

fn verify_layout(case: Case, code: &MethodCode) -> (BTreeSet<u32>, u32) {
    // In physical order: outer test, extra-entry goto, first short-circuit test, second test,
    // chain-producer goto. Keep this small branch shape explicit without rebuilding a CFG.
    let [outer, extra_goto, first_test, second_test, chain_goto] = code.branches.as_slice() else {
        panic!(
            "expected exactly five ordered branches: {:?}",
            code.branches
        );
    };
    assert!((0x99..=0xa6).contains(&outer.opcode));
    assert_eq!([extra_goto.opcode, chain_goto.opcode], [0xa7, 0xa7]);
    assert!((0x99..=0xa6).contains(&first_test.opcode));
    assert_eq!(second_test.opcode, 0x99, "the last test branches on false");

    let first_test_head = outer.target;
    assert_eq!(next(code, first_test_head).bci, first_test.from);
    let second_test_head = next(code, first_test.from).bci;
    assert_eq!(next(code, second_test_head).bci, second_test.from);
    let extra = next(code, outer.from).bci;
    let chain = next(code, second_test.from).bci;
    let shared = second_test.target;
    assert_eq!(next(code, extra).bci, extra_goto.from);
    assert_eq!(next(code, chain).bci, chain_goto.from);
    assert_eq!(extra_goto.target, chain_goto.target);
    let consumer = extra_goto.target;
    assert_eq!(
        next(code, shared).bci,
        consumer,
        "the false leaf falls through to the join"
    );
    assert_eq!(at(code, consumer).opcode, 0xb3, "the join is putstatic");

    let extra_value = constant(at(code, extra).opcode);
    let shared_value = constant(at(code, shared).opcode);
    let chain_value = constant(at(code, chain).opcode);
    assert_eq!(
        [extra_value, shared_value, chain_value],
        match case.operator {
            Operator::And => [Some(1), Some(0), Some(1)],
            Operator::Or => [Some(0), Some(0), Some(1)],
        },
        "the outer, false, and true producers have the expected values"
    );
    assert_eq!(BTreeSet::from([extra, shared, chain]).len(), 3);
    match case.operator {
        Operator::And => {
            assert_eq!(first_test.opcode, 0x99);
            assert_eq!(first_test.target, shared);
        }
        Operator::Or => {
            assert_eq!(first_test.opcode, 0x9a);
            assert_eq!(first_test.target, chain);
        }
    }
    assert_ne!(
        shared_value, chain_value,
        "the last test selects complementary 0/1 leaves"
    );
    assert_eq!(
        [extra_goto.target, chain_goto.target],
        [consumer, consumer],
        "both transfer edges reach the same field consumer"
    );

    let roles = BTreeSet::from([
        0,
        extra,
        first_test_head,
        second_test_head,
        shared,
        chain,
        consumer,
    ]);
    assert_eq!(roles.len(), 7, "seven distinct candidate blocks");
    let suffix = code
        .instructions
        .iter()
        .skip_while(|instruction| instruction.bci != consumer)
        .map(|instruction| instruction.opcode)
        .collect::<Vec<_>>();
    assert_eq!(suffix, [0xb3, 0xb2, 0x04, 0x60, 0xb3, 0xb1]);
    (roles, consumer)
}

fn expected_output(case: Case) -> String {
    let mut output = String::new();
    for extra in [false, true] {
        for first in [false, true] {
            for second in [false, true] {
                let result = match case.operator {
                    Operator::And => extra || (first && second),
                    Operator::Or => !extra && (first || second),
                };
                output.push_str(&format!(
                    "{extra},{first},{second},{result},1,{}\n",
                    case.prefix_value
                ));
            }
        }
    }
    output
}

fn quoted_bcis(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| line.trim_start().strip_prefix("// @bytecode "))
        .flat_map(str::split_whitespace)
        .map(|bci| bci.parse().expect("quoted BCI is an integer"))
        .collect()
}

#[test]
fn extra_entry_and_renamed_or_variant_keep_complete_refusal_evidence() {
    for case in CASES {
        let scratch = ScratchDir::new("short-circuit-extra-entry");
        compile_java8(
            scratch.path(),
            &[(case.file, case.source), ("Runner.java", RUNNER)],
            false,
        );
        let class = fs::read(scratch.path().join(format!("{}.class", case.class)))
            .expect("javac produced the Java 8 class");
        let code = inspect(&class, case.method);
        let (roles, consumer) = verify_layout(case, &code);

        let run = Command::new(java_tool("java"))
            .args(["-Xverify:all", "-cp"])
            .arg(scratch.path())
            .arg("Runner")
            .args([case.class, case.method, case.field, case.tail, case.prefix])
            .output()
            .expect("java starts");
        assert!(
            run.status.success(),
            "{} failed -Xverify:all:\n{}",
            case.class,
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            String::from_utf8(run.stdout).expect("runtime output is UTF-8"),
            expected_output(case),
            "all eight input combinations produce the result and increment tail once"
        );

        let snapshot = open_snapshot(class);
        let mut budget = task_budget(&[]).expect("bounded default budget");
        let source = recover_class_source(
            &snapshot,
            case.class,
            EnvironmentPolicy::SingleClass,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        );
        let method = source
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == case.method.as_bytes())
            .expect("target method exists");
        let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
            panic!(
                "{} did not produce a recovery report: {:?}",
                case.method, method.outcome
            );
        };
        assert_ne!(
            report.quality,
            jarde_jvm::ir::Quality::Structured,
            "{}",
            report.text
        );
        assert_eq!(
            report.fallbacks.as_slice(),
            ["jre_region_short_circuit_value_unproved"],
            "the complete candidate has one refusal reason"
        );
        assert!(
            !report.text.contains(&format!("{} =", case.field)) && !report.text.contains("if ("),
            "no partial Java field assignment or conditional was emitted:\n{}",
            report.text
        );
        assert!(
            report.regions.iter().any(|region| {
                !region.structured
                    && region.code == Some("jre_region_short_circuit_value_unproved")
                    && roles.iter().all(|block| region.blocks.contains(block))
            }),
            "one refused Region covers the seven observed block roles {roles:?}: {:?}",
            report.regions
        );

        let quote_lines = report
            .text
            .lines()
            .filter(|line| line.trim_start().starts_with("// @bytecode "))
            .collect::<Vec<_>>();
        assert_eq!(
            quote_lines.len(),
            1,
            "one complete bytecode quote:\n{}",
            report.text
        );
        let quoted = quoted_bcis(&report.text);
        let decoded = code
            .instructions
            .iter()
            .map(|instruction| instruction.bci)
            .collect::<Vec<_>>();
        assert_eq!(
            quoted, decoded,
            "quote matches every decoded BCI, in order and once"
        );
        for bci in decoded {
            assert!(
                !report.source_map.of_bci(bci).is_empty(),
                "decoded instruction BCI {bci} is absent from the source map"
            );
        }

        let writes = report
            .fields
            .iter()
            .filter(|field| {
                field.access == "write" && field.name == case.field && field.descriptor == "Z"
            })
            .collect::<Vec<_>>();
        assert_eq!(writes.len(), 1, "one target boolean field record");
        let write = writes[0];
        assert_eq!(write.bci, consumer);
        assert!(write.is_static);
        assert!(
            !write.presented(),
            "the target field remains unpresented: {write:?}"
        );
        assert_eq!(
            write.refusal.as_ref().map(|refusal| refusal.code),
            Some("jre_field_not_emitted")
        );
    }
}
