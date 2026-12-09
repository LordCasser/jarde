//! End-to-end and controlled-recompilation tests for Change B Task 4:
//! 1. Multi-level `if / else if / else` closing brace alignment (including inside loops).
//! 2. Adjacent identical non-generic reference/array `checkcast` collapse with preserved outer BCI
//!    derived anchor, plus distinct-reference and primitive-narrowing non-collapse controls.
//! 3. Single-class `Engine::class_source_with_style(Ergonomic)` closed-scope same-package guards,
//!    `ClassRef::Name` scan reuse, `ClassRef::Definition` zero-sibling-header root scan,
//!    cancellation propagation, `SourceMap` conflict rejection, `class_map` rebinding, and JSON
//!    derived-offset clearing.
//! 4. Single-method `Engine::recover_method_with_style(Ergonomic)` and
//!    `Engine::recover_target_with_style(Ergonomic)` bare-root trailing void `return;` elision,
//!    zero-import guarantee, synchronized FNV-1a-128 `ArtifactBinding`, and `SourceMap` /
//!    `expected_artifact` conflict rejection.

mod common;

use common::{
    ScratchDir, class_source_request, compile_java8, java_tool, open_snapshot, store_jar,
};
use jarde::*;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::slice;

fn fnv1a_128_hex(text: &str) -> String {
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET_BASIS;
    for byte in text.as_bytes() {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:032x}")
}

fn run_java(cp: &Path, main: &str) -> String {
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(cp)
        .arg(main)
        .output()
        .expect("java starts");
    assert!(
        out.status.success(),
        "java -Xverify:all {main} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn compile_java8_with_cp(dir: &Path, cp: Option<&Path>, sources: &[(&str, &str)]) {
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&path, content).expect("write source");
        paths.push(path);
    }
    let mut cmd = Command::new(java_tool("javac"));
    cmd.args(["--release", "8"]);
    if let Some(cp) = cp {
        cmd.arg("-cp").arg(cp);
    }
    cmd.arg("-d").arg(dir).args(&paths);
    let out = cmd.output().expect("javac starts");
    assert!(
        out.status.success(),
        "javac --release 8 failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn default_budget() -> Budget {
    task_budget(&[]).expect("default task budget")
}

/// Builds a valid Java 6 (major 50, no StackMapTable required) class file:
/// `public class DoubleCheckcast { public static byte[] unwrap(Object x) { ... } }`
/// containing two adjacent identical `checkcast [B` instructions at BCI 1 and BCI 4:
///   0: aload_0
///   1: checkcast [B
///   4: checkcast [B
///   7: areturn
fn build_adjacent_double_checkcast_class() -> Vec<u8> {
    let mut out = Vec::new();
    let push_u16 = |buf: &mut Vec<u8>, v: u16| buf.extend_from_slice(&v.to_be_bytes());
    let push_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_be_bytes());
    let push_utf8 = |buf: &mut Vec<u8>, s: &str| {
        buf.push(1); // CONSTANT_Utf8
        push_u16(buf, u16::try_from(s.len()).unwrap());
        buf.extend_from_slice(s.as_bytes());
    };
    let push_class = |buf: &mut Vec<u8>, name_idx: u16| {
        buf.push(7); // CONSTANT_Class
        push_u16(buf, name_idx);
    };

    // Magic + version 50.0 (Java 6)
    push_u32(&mut out, 0xCAFE_BABE);
    push_u16(&mut out, 0);
    push_u16(&mut out, 50);

    // Constant pool (9 entries -> count = 10):
    // 1: Utf8 "DoubleCheckcast"
    // 2: Class #1
    // 3: Utf8 "java/lang/Object"
    // 4: Class #3
    // 5: Utf8 "[B"
    // 6: Class #5
    // 7: Utf8 "unwrap"
    // 8: Utf8 "(Ljava/lang/Object;)[B"
    // 9: Utf8 "Code"
    push_u16(&mut out, 10);
    push_utf8(&mut out, "DoubleCheckcast");
    push_class(&mut out, 1);
    push_utf8(&mut out, "java/lang/Object");
    push_class(&mut out, 3);
    push_utf8(&mut out, "[B");
    push_class(&mut out, 5);
    push_utf8(&mut out, "unwrap");
    push_utf8(&mut out, "(Ljava/lang/Object;)[B");
    push_utf8(&mut out, "Code");

    // ACC_PUBLIC | ACC_SUPER
    push_u16(&mut out, 0x0021);
    // this_class = #2, super_class = #4
    push_u16(&mut out, 2);
    push_u16(&mut out, 4);
    // interfaces_count = 0, fields_count = 0
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);

    // methods_count = 1
    push_u16(&mut out, 1);
    // ACC_PUBLIC | ACC_STATIC
    push_u16(&mut out, 0x0009);
    // name_index = #7, descriptor_index = #8
    push_u16(&mut out, 7);
    push_u16(&mut out, 8);
    // attributes_count = 1 (Code)
    push_u16(&mut out, 1);
    push_u16(&mut out, 9); // "Code"
    let code: [u8; 8] = [
        0x2a, // 0: aload_0
        0xc0, 0x00, 0x06, // 1: checkcast #6 ([B)
        0xc0, 0x00, 0x06, // 4: checkcast #6 ([B)
        0xb0, // 7: areturn
    ];
    let attr_len = 2 + 2 + 4 + code.len() + 2 + 2;
    push_u32(&mut out, u32::try_from(attr_len).unwrap());
    push_u16(&mut out, 1); // max_stack
    push_u16(&mut out, 1); // max_locals
    push_u32(&mut out, u32::try_from(code.len()).unwrap());
    out.extend_from_slice(&code);
    push_u16(&mut out, 0); // exception_table_length
    push_u16(&mut out, 0); // code attributes_count

    // class attributes_count = 0
    push_u16(&mut out, 0);
    out
}

#[test]
fn multi_level_else_if_alignment_recompiles_and_matches_original_execution() {
    let scratch = ScratchDir::new("b4-else-if-align");
    let orig_dir = scratch.path().join("orig");
    let recomp_dir = scratch.path().join("recomp");
    fs::create_dir_all(&orig_dir).unwrap();
    fs::create_dir_all(&recomp_dir).unwrap();

    let source = r#"package ladder;

public class ElseIfAlign {
    public static int classifyLoop(int[] values) {
        int acc = 0;
        int i = 0;
        while (i < values.length) {
            int v = values[i];
            if (v < 0) {
                acc = acc - 10;
            } else if (v == 0) {
                acc = acc + 1;
            } else if (v < 10) {
                acc = acc + v;
            } else {
                acc = acc + 100;
            }
            i = i + 1;
        }
        return acc;
    }

    public static String topLevel(int x) {
        if (x < 0) {
            return "neg";
        } else if (x == 0) {
            return "zero";
        } else if (x == 1) {
            return "one";
        } else {
            return "many";
        }
    }

    public static void main(String[] args) {
        int[] xs = new int[] { -3, 0, 4, 25, 0, 7 };
        System.out.println(classifyLoop(xs) + "|" + topLevel(-1) + "," + topLevel(0) + "," + topLevel(1) + "," + topLevel(9));
    }
}
"#;
    compile_java8(&orig_dir, &[("ladder/ElseIfAlign.java", source)], false);
    let class_bytes = fs::read(orig_dir.join("ladder/ElseIfAlign.class")).unwrap();
    let jar = store_jar(&[(b"ladder/ElseIfAlign.class", &class_bytes)]);
    let snapshot = open_snapshot(jar);
    let req = class_source_request(&snapshot, "ladder/ElseIfAlign", EnvironmentPolicy::PlainJar);
    let mut budget = default_budget();
    let OperationOutcome::Performed(report) = Engine::new()
        .class_source(slice::from_ref(&snapshot), &req, &mut budget)
        .expect("class_source")
    else {
        panic!("expected performed class_source");
    };
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    // Inside `while` in class-source, every `else if` / `else` closing brace must align at 12 spaces.
    assert!(
        report.text.contains(
            "            if (local3 < 0) {\n                local1 = local1 - 10;\n            } else if (local3 == 0) {\n                local1 = local1 + 1;\n            } else if (local3 < 10) {\n                local1 = local1 + local3;\n            } else {\n                local1 = local1 + 100;\n            }\n"
        ),
        "expected aligned while/else-if braces:\n{}",
        report.text
    );
    // Top-level `if / else if / else` in class-source must align at 8 spaces.
    assert!(
        report.text.contains(
            "        if (arg0 < 0) {\n            return \"neg\";\n        } else if (arg0 == 0) {\n            return \"zero\";\n        } else if (arg0 == 1) {\n            return \"one\";\n        } else {\n            return \"many\";\n        }\n"
        ),
        "expected aligned top-level else-if braces:\n{}",
        report.text
    );

    compile_java8_with_cp(
        &recomp_dir,
        None,
        &[("ladder/ElseIfAlign.java", &report.text)],
    );
    assert_eq!(
        run_java(&recomp_dir, "ladder.ElseIfAlign"),
        run_java(&orig_dir, "ladder.ElseIfAlign")
    );
}

#[test]
fn adjacent_identical_checkcast_collapses_preserves_outer_bci_and_matches_runtime() {
    let class_bytes = build_adjacent_double_checkcast_class();
    let jar = store_jar(&[(b"DoubleCheckcast.class", &class_bytes)]);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();

    // 1. Class-source recovers a single `(byte[])` cast with zero duplicate cast.
    let req = class_source_request(&snapshot, "DoubleCheckcast", EnvironmentPolicy::PlainJar);
    let mut budget = default_budget();
    let OperationOutcome::Performed(report) = engine
        .class_source(slice::from_ref(&snapshot), &req, &mut budget)
        .expect("class_source")
    else {
        panic!("expected performed class_source");
    };
    assert!(
        report.text.contains("return (byte[]) arg0;"),
        "expected single (byte[]) cast:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("(byte[]) (byte[])"),
        "duplicate checkcast must collapse:\n{}",
        report.text
    );

    // 2. Method recovery SourceMap retains BOTH inner (BCI 1) and outer (BCI 4) checkcast anchors.
    let method_id = report.methods[0].item.identity.clone();
    let method_req = MethodOperationRequest {
        method: MethodRef::Method { method: method_id },
        environment: req.environment.clone(),
    };
    let mut method_budget = default_budget();
    let OperationOutcome::Performed(method_report) = engine
        .recover_target_with_evidence(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_8,
            &method_req,
            &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
            &mut method_budget,
        )
        .expect("recover_target_with_evidence")
    else {
        panic!("expected performed method recovery");
    };
    let rec = method_report.recovered.recovery();
    assert!(rec.text.contains("return (byte[]) arg0;"), "{}", rec.text);
    assert!(
        rec.text_of_bci(1).contains(&"(byte[]) arg0"),
        "inner checkcast BCI 1 must anchor the cast: {:?}",
        rec.text_of_bci(1)
    );
    assert!(
        rec.text_of_bci(4).contains(&"(byte[]) arg0"),
        "outer checkcast BCI 4 must remain anchored as derived origin: {:?}",
        rec.text_of_bci(4)
    );

    // 3. Recompile and compare runtime behavior (valid byte[], null, and ClassCastException)
    //    against the original hand-crafted class file.
    let scratch = ScratchDir::new("b4-double-checkcast");
    let orig_dir = scratch.path().join("orig");
    let recomp_dir = scratch.path().join("recomp");
    fs::create_dir_all(&orig_dir).unwrap();
    fs::create_dir_all(&recomp_dir).unwrap();
    fs::write(orig_dir.join("DoubleCheckcast.class"), &class_bytes).unwrap();
    let driver = r#"public class Driver {
    public static void main(String[] args) {
        byte[] ok = DoubleCheckcast.unwrap(new byte[] { 10, 20, 30 });
        byte[] nil = DoubleCheckcast.unwrap(null);
        String err = "none";
        try {
            DoubleCheckcast.unwrap("not-bytes");
        } catch (ClassCastException e) {
            err = "cce";
        }
        System.out.println(ok.length + "," + ok[1] + "," + (nil == null) + "," + err);
    }
}
"#;
    compile_java8_with_cp(&orig_dir, Some(&orig_dir), &[("Driver.java", driver)]);
    compile_java8_with_cp(
        &recomp_dir,
        None,
        &[
            ("DoubleCheckcast.java", &report.text),
            ("Driver.java", driver),
        ],
    );
    assert_eq!(
        run_java(&recomp_dir, "Driver"),
        run_java(&orig_dir, "Driver")
    );

    // 4. Negative controls: distinct reference casts and primitive narrowing casts are NOT collapsed.
    let ctrl_dir = scratch.path().join("ctrl_orig");
    let ctrl_recomp = scratch.path().join("ctrl_recomp");
    fs::create_dir_all(&ctrl_dir).unwrap();
    fs::create_dir_all(&ctrl_recomp).unwrap();
    let ctrl_source = r#"package casts;

public class CastControls {
    public static Object distinctRefs(Object x) {
        return (Number) (Runnable) x;
    }

    public static int primitiveNarrow(long x) {
        return (byte) (int) (float) x;
    }

    public static int instanceOfBytes(Object x) {
        if (x instanceof byte[]) {
            return ((byte[]) x).length;
        }
        return -1;
    }

    public static void main(String[] args) {
        String cce = "ok";
        try {
            distinctRefs("no");
        } catch (ClassCastException e) {
            cce = "cce";
        }
        System.out.println(cce + "|" + primitiveNarrow(1000L) + "|" + instanceOfBytes(new byte[] { 1, 2 }) + "|" + instanceOfBytes("x"));
    }
}
"#;
    compile_java8(
        &ctrl_dir,
        &[("casts/CastControls.java", ctrl_source)],
        false,
    );
    let ctrl_bytes = fs::read(ctrl_dir.join("casts/CastControls.class")).unwrap();
    let ctrl_snap = open_snapshot(store_jar(&[(b"casts/CastControls.class", &ctrl_bytes)]));
    let ctrl_req = class_source_request(
        &ctrl_snap,
        "casts/CastControls",
        EnvironmentPolicy::PlainJar,
    );
    let mut ctrl_budget = default_budget();
    let OperationOutcome::Performed(ctrl_report) = engine
        .class_source(slice::from_ref(&ctrl_snap), &ctrl_req, &mut ctrl_budget)
        .expect("ctrl class_source")
    else {
        panic!("expected performed ctrl class_source");
    };
    assert!(
        ctrl_report
            .text
            .contains("(java.lang.Number) (java.lang.Object) (java.lang.Runnable) arg0"),
        "distinct reference casts must not collapse:\n{}",
        ctrl_report.text
    );
    assert!(
        ctrl_report.text.contains("(byte) (int) (float) arg0"),
        "primitive narrowing casts must not collapse:\n{}",
        ctrl_report.text
    );
    assert!(
        !ctrl_report.text.contains("(byte[]) (byte[])"),
        "instanceof byte[] branch must not emit duplicate cast:\n{}",
        ctrl_report.text
    );
    compile_java8_with_cp(
        &ctrl_recomp,
        None,
        &[("casts/CastControls.java", &ctrl_report.text)],
    );
    assert_eq!(
        run_java(&ctrl_recomp, "casts.CastControls"),
        run_java(&ctrl_dir, "casts.CastControls")
    );
}

#[test]
fn class_source_with_style_enforces_closed_scope_guards_conflict_check_and_json_consistency() {
    let scratch = ScratchDir::new("b4-class-source-ergo");
    let orig_dir = scratch.path().join("orig");
    fs::create_dir_all(&orig_dir).unwrap();

    // Same-package `String` shadows `java.lang.String`, while `java.io.PrintStream` and
    // `java.lang.System` are safely shortenable. `Demo` also declares a nested static class
    // so canonical `member_family.projection.derived` is populated and must be cleared in Ergonomic.
    let shadow_string = r#"package ergo;

public class String {
    public final int code;
    public String(int code) { this.code = code; }
}
"#;
    let demo_src = r#"package ergo;

import java.io.PrintStream;

public class Demo {
    public static class Nested {
        public static int value() {
            return 42;
        }
    }

    public static void printInfo(java.lang.Object arg, double d) {
        PrintStream out = java.lang.System.out;
        if (arg != null) {
            String local = new String(Nested.value());
            java.lang.String label = "pi=";
            out.println(label + 3.14 + ":" + local.code + ":" + d);
        }
    }

    public static void main(java.lang.String[] args) {
        printInfo("go", 1.5);
    }
}
"#;
    let simple_src = r#"package ergo;

import java.io.PrintStream;

public class Simple {
    public static void emit(java.lang.Object arg) {
        PrintStream out = java.lang.System.out;
        if (arg == null) {
            java.lang.String s = "ok";
            out.println(s + 3.14);
        }
        out.println("done");
    }
}
"#;
    compile_java8(
        &orig_dir,
        &[
            ("ergo/String.java", shadow_string),
            ("ergo/Demo.java", demo_src),
            ("ergo/Simple.java", simple_src),
        ],
        false,
    );
    let string_bytes = fs::read(orig_dir.join("ergo/String.class")).unwrap();
    let demo_bytes = fs::read(orig_dir.join("ergo/Demo.class")).unwrap();
    let nested_bytes = fs::read(orig_dir.join("ergo/Demo$Nested.class")).unwrap();
    let simple_bytes = fs::read(orig_dir.join("ergo/Simple.class")).unwrap();

    let jar = store_jar(&[
        (b"ergo/String.class", &string_bytes),
        (b"ergo/Demo.class", &demo_bytes),
        (b"ergo/Demo$Nested.class", &nested_bytes),
        (b"ergo/Simple.class", &simple_bytes),
    ]);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();

    // 1. Conflict check: Ergonomic + SourceMap is immediately rejected with `ergonomic_source_map_unsupported`.
    let demo_req = class_source_request(&snapshot, "ergo/Demo", EnvironmentPolicy::PlainJar);
    let conflict_err = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &demo_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
            &mut default_budget(),
        )
        .expect_err("Ergonomic + SourceMap must be rejected");
    assert!(
        matches!(conflict_err, Error::InvalidInput { ref code, .. } if code == "ergonomic_source_map_unsupported"),
        "unexpected error: {conflict_err:?}"
    );

    // 2. Canonical vs Ergonomic on `ergo/Demo` (ClassRef::Name, single ZIP, SnapshotAll, PlainJar).
    let mut canon_budget = default_budget();
    let OperationOutcome::Performed(canon_report) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &demo_req,
            EmissionStyle::Canonical,
            &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
            &mut canon_budget,
        )
        .expect("canonical Demo")
    else {
        panic!("expected performed canonical Demo");
    };
    let canon_json = serde_json::to_value(&canon_report).expect("serialize canonical");
    let canon_derived_len = canon_json["member_family"]["projection"]["derived"]
        .as_array()
        .map_or(0, Vec::len);
    assert!(
        canon_derived_len > 0,
        "canonical Demo with folded Nested should populate member_family derived offsets: {canon_json}"
    );

    let mut ergo_budget = default_budget();
    let OperationOutcome::Performed(ergo_report) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &demo_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut ergo_budget,
        )
        .expect("ergonomic Demo")
    else {
        panic!("expected performed ergonomic Demo");
    };
    assert!(matches!(
        ergo_report.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        ergo_report.text.contains("import java.io.PrintStream;"),
        "closed single-ZIP scope should shorten PrintStream:\n{}",
        ergo_report.text
    );
    // Same-package `ergo.String` MUST prevent shortening `java.lang.String`!
    assert!(
        ergo_report.text.contains("java.lang.String"),
        "same-package String collision must keep java.lang.String qualified:\n{}",
        ergo_report.text
    );
    assert!(
        !ergo_report.text.contains("extends java.lang.Object"),
        "{}",
        ergo_report.text
    );
    assert!(
        !ergo_report.text.contains("// jarde: presentation"),
        "{}",
        ergo_report.text
    );
    assert!(
        !ergo_report.text.contains("// @method"),
        "{}",
        ergo_report.text
    );
    assert!(ergo_report.text.contains("3.14"), "{}", ergo_report.text);
    assert!(
        ergo_report.text.contains("if (arg0 != null)"),
        "{}",
        ergo_report.text
    );

    // `class_map` digest matches rewritten `ergo_report.text` and carries zero stale records.
    assert_eq!(
        ergo_report.class_map.state(),
        &ClassSourceMapState::NotRequested
    );
    assert!(ergo_report.class_map.records().is_empty());
    assert!(ergo_report.class_map.metadata().is_empty());
    assert!(ergo_report.class_map.gaps().is_empty());
    assert_eq!(
        ergo_report.class_map.digest(),
        *blake3::hash(ergo_report.text.as_bytes()).as_bytes()
    );
    // Serialized JSON clears all top-level canonical derived byte offsets while keeping each
    // method's own canonical `outcome.report`.
    let ergo_json = serde_json::to_value(&ergo_report).expect("serialize ergonomic");
    assert_eq!(
        ergo_json["integer_constant_projections"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        ergo_json["member_family"]["projection"]["derived"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "ergonomic JSON must clear member_family derived offsets: {}",
        ergo_json["member_family"]
    );
    // Per-method recovery outcome still holds its own canonical text.
    let print_method = ergo_report
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"printInfo")
        .expect("printInfo method");
    match &print_method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => {
            assert!(
                report.text.contains("// @method printInfo"),
                "per-method outcome report stays canonical: {}",
                report.text
            );
        }
        other => panic!("expected Recovered printInfo, got {other:?}"),
    }

    // Recompile ergonomic Demo.java against `ergo/String.class` and verify exact runtime match!
    let recomp_dir = scratch.path().join("recomp_ergo");
    fs::create_dir_all(recomp_dir.join("ergo")).unwrap();
    fs::write(recomp_dir.join("ergo/String.class"), &string_bytes).unwrap();
    compile_java8_with_cp(
        &recomp_dir,
        Some(&recomp_dir),
        &[("ergo/Demo.java", &ergo_report.text)],
    );
    assert_eq!(
        run_java(&recomp_dir, "ergo.Demo"),
        run_java(&orig_dir, "ergo.Demo")
    );

    // 3. `ClassRef::Name` scan reuse vs `ClassRef::Definition` zero-sibling-header root scan on `ergo/Simple`.
    let simple_name_req =
        class_source_request(&snapshot, "ergo/Simple", EnvironmentPolicy::PlainJar);
    let mut name_canon_budget = default_budget();
    let OperationOutcome::Performed(simple_canon) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &simple_name_req,
            EmissionStyle::Canonical,
            &RecoveryEvidenceRequest::essential(),
            &mut name_canon_budget,
        )
        .expect("canonical Simple by name")
    else {
        panic!("expected performed Simple");
    };
    let mut name_ergo_budget = default_budget();
    let OperationOutcome::Performed(simple_ergo_by_name) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &simple_name_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut name_ergo_budget,
        )
        .expect("ergonomic Simple by name")
    else {
        panic!("expected performed ergonomic Simple");
    };
    // Reusing `ClassRef::Name` directory scan avoids double-charging `ArchiveEntries`!
    assert_eq!(
        simple_ergo_by_name.usage.archive_entries, simple_canon.usage.archive_entries,
        "ClassRef::Name must reuse binding directory scan without double-charging ArchiveEntries"
    );
    assert_eq!(simple_ergo_by_name.usage.class_headers, 1);

    let simple_def = simple_canon.class.clone();
    let simple_def_req = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Definition {
            definition: simple_def.clone(),
        },
        environment: simple_name_req.environment.clone(),
    };
    let mut def_ergo_budget = default_budget();
    let OperationOutcome::Performed(simple_ergo_by_def) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &simple_def_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut def_ergo_budget,
        )
        .expect("ergonomic Simple by definition")
    else {
        panic!("expected performed ergonomic Simple by definition");
    };
    assert_eq!(simple_ergo_by_def.text, simple_ergo_by_name.text);
    // Root directory entry names scanned, ZERO sibling `.class` headers read!
    assert_eq!(simple_ergo_by_def.usage.class_headers, 1);
    assert!(simple_ergo_by_def.usage.archive_entries >= 4);

    // 4. Closed-scope safety guards: all non-closed cases conservatively pass `None` (no `import`,
    //    FQCNs retained, scope-independent simplifications still applied).
    let assert_scope_independent_only = |label: &str, text: &str| {
        assert!(
            !text.contains("import "),
            "{label} must not insert imports:\n{text}"
        );
        assert!(
            text.contains("java.io.PrintStream"),
            "{label} must preserve FQCN:\n{text}"
        );
        assert!(
            !text.contains("extends java.lang.Object"),
            "{label} must still omit extends Object:\n{text}"
        );
        assert!(
            !text.contains("// jarde: presentation"),
            "{label} must still strip boilerplate comments:\n{text}"
        );
        assert!(
            text.contains("if (arg0 == null)"),
            "{label} must still simplify null negation:\n{text}"
        );
        assert!(
            text.contains("3.14"),
            "{label} must still simplify hex floats:\n{text}"
        );
    };

    // (4a) StandaloneClass snapshot + SingleClass policy
    let standalone = open_snapshot(simple_bytes.clone());
    let standalone_req = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("ergo/Simple"),
        },
        environment: EnvironmentRequest {
            snapshot: standalone.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let OperationOutcome::Performed(standalone_report) = engine
        .class_source_with_style(
            slice::from_ref(&standalone),
            &standalone_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("standalone ergonomic")
    else {
        panic!("expected performed standalone");
    };
    assert_scope_independent_only("StandaloneClass/SingleClass", &standalone_report.text);

    // (4b) ArtifactTree scope on ZIP snapshot
    let mut tree_req = simple_name_req.clone();
    tree_req.environment.scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".to_owned()),
    };
    let OperationOutcome::Performed(tree_report) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &tree_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("ArtifactTree ergonomic")
    else {
        panic!("expected performed ArtifactTree");
    };
    assert_scope_independent_only("ArtifactTree", &tree_report.text);

    // (4c) Multi-snapshot (`content.len() == 2`)
    let extra_jar = open_snapshot(store_jar(&[(b"other/Extra.class", &string_bytes)]));
    let OperationOutcome::Performed(multi_report) = engine
        .class_source_with_style(
            &[snapshot.clone(), extra_jar],
            &simple_name_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("multi-snapshot ergonomic")
    else {
        panic!("expected performed multi-snapshot");
    };
    assert_scope_independent_only("MultiSnapshot", &multi_report.text);

    // (4d) `ClassRef::Definition` with tight `ArchiveEntries` budget: enough to bind & recover
    //      `Simple`, but not enough for a full root directory scan -> degrades conservatively to
    //      `None` (no imports).
    let mut def_canon_budget = default_budget();
    let OperationOutcome::Performed(simple_canon_by_def) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &simple_def_req,
            EmissionStyle::Canonical,
            &RecoveryEvidenceRequest::essential(),
            &mut def_canon_budget,
        )
        .expect("canonical Simple by definition")
    else {
        panic!("expected performed canonical Simple by definition");
    };
    let mut tight_limits = task_limits(&[]).unwrap();
    tight_limits.archive_entries = simple_canon_by_def.usage.archive_entries + 2;
    let mut tight_budget = Budget::new(tight_limits);
    let OperationOutcome::Performed(tight_report) = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &simple_def_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut tight_budget,
        )
        .expect("tight archive_entries ergonomic")
    else {
        panic!("expected performed tight archive_entries");
    };
    assert_scope_independent_only("TightArchiveEntries", &tight_report.text);

    // (4e) Cancellation propagation: pre-cancelled token on `ClassRef::Definition` returns `Error::Cancelled`.
    let cancelled_budget = default_budget();
    cancelled_budget.cancellation_token().cancel();
    let mut cancelled_budget = cancelled_budget;
    let cancel_err = engine
        .class_source_with_style(
            slice::from_ref(&snapshot),
            &simple_def_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut cancelled_budget,
        )
        .expect_err("cancelled request must propagate Error::Cancelled");
    assert!(
        matches!(cancel_err, Error::Cancelled { .. }),
        "expected Error::Cancelled, got {cancel_err:?}"
    );
}

#[test]
fn recover_method_and_target_with_style_elide_void_return_sync_binding_and_reject_conflicts() {
    let scratch = ScratchDir::new("b4-method-ergo");
    let orig_dir = scratch.path().join("orig");
    fs::create_dir_all(&orig_dir).unwrap();

    let source = r#"package meth;

public class VoidTarget {
    public static void work(Object arg0, int limit) {
        java.io.PrintStream out = java.lang.System.out;
        int i = 0;
        while (i < limit) {
            if (arg0 == null) {
                out.println("early");
                return;
            }
            i = i + 1;
        }
        out.println(3.14);
        out.println("done");
    }
}
"#;
    compile_java8(&orig_dir, &[("meth/VoidTarget.java", source)], false);
    let class_bytes = fs::read(orig_dir.join("meth/VoidTarget.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[(b"meth/VoidTarget.class", &class_bytes)]));
    let engine = Engine::new();

    let env_req = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let op_req = MethodOperationRequest {
        method: MethodRef::Name {
            class: ClassNameQuery::internal("meth/VoidTarget"),
            name: JvmBytes(b"work".to_vec()),
            descriptor: Some(JvmBytes(b"(Ljava/lang/Object;I)V".to_vec())),
        },
        environment: env_req.clone(),
    };

    // 1. Canonical target recovery baseline.
    let OperationOutcome::Performed(canon_target) = engine
        .recover_target_with_style(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_8,
            &op_req,
            EmissionStyle::Canonical,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("canonical recover_target_with_style")
    else {
        panic!("expected performed canonical target");
    };
    let canon_rec = canon_target.recovered.recovery();
    assert!(
        canon_rec.text.contains("// @method work"),
        "{}",
        canon_rec.text
    );
    assert!(
        canon_rec.text.contains("    return;\n}\n"),
        "{}",
        canon_rec.text
    );
    let canon_binding = canon_rec
        .artifact
        .binding()
        .expect("canonical binding present")
        .clone();
    assert_eq!(canon_binding.text_bytes(), canon_rec.text.len() as u64);
    assert_eq!(canon_binding.text_digest(), fnv1a_128_hex(&canon_rec.text));

    // 2. Ergonomic target recovery: strips banners, converts hex float, preserves early `return;`
    //    inside `if`, elides bare root trailing `return;`, never inserts `import`, and keeps
    //    `artifact.binding` synchronized with rewritten `text`.
    let OperationOutcome::Performed(ergo_target) = engine
        .recover_target_with_style(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_8,
            &op_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("ergonomic recover_target_with_style")
    else {
        panic!("expected performed ergonomic target");
    };
    let ergo_rec = ergo_target.recovered.recovery();
    assert!(ergo_rec.text.starts_with("{\n"), "{}", ergo_rec.text);
    assert!(!ergo_rec.text.contains("// @method"), "{}", ergo_rec.text);
    assert!(
        !ergo_rec.text.contains("// @declaration"),
        "{}",
        ergo_rec.text
    );
    assert!(
        !ergo_rec.text.contains("// recovered from bytecode"),
        "{}",
        ergo_rec.text
    );
    assert!(!ergo_rec.text.contains("import "), "{}", ergo_rec.text);
    assert!(
        ergo_rec.text.contains("java.io.PrintStream"),
        "method ergonomic must keep qualified names:\n{}",
        ergo_rec.text
    );
    assert!(ergo_rec.text.contains("3.14"), "{}", ergo_rec.text);
    // Early return inside nested `if` preserved:
    assert!(
        ergo_rec.text.contains("return;\n        }"),
        "early return inside loop/if must stay:\n{}",
        ergo_rec.text
    );
    // Root trailing void `return;` elided:
    assert!(
        ergo_rec.text.ends_with(".println(\"done\");\n}\n"),
        "expected bare root trailing return; to be elided:\n{}",
        ergo_rec.text
    );
    assert!(ergo_rec.source_map.is_empty());
    let ergo_binding = ergo_rec
        .artifact
        .binding()
        .expect("ergonomic binding present");
    assert_eq!(ergo_binding.text_bytes(), ergo_rec.text.len() as u64);
    assert_eq!(ergo_binding.text_digest(), fnv1a_128_hex(&ergo_rec.text));
    assert_ne!(ergo_binding.text_digest(), canon_binding.text_digest());

    // 3. Direct `Engine::recover_method_with_style(Ergonomic)` matches `recover_target_with_style`.
    let resolution_env = env_req
        .build(slice::from_ref(&snapshot))
        .expect("build env");
    let method_req = MethodAnalysisRequest {
        environment: resolution_env,
        method: canon_target.method.clone(),
        stages: MethodOperation::Recovery.stages().to_vec(),
    };
    let direct_ergo = engine
        .recover_method_with_style(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_8,
            &method_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("recover_method_with_style ergonomic");
    assert_eq!(direct_ergo.recovery().text, ergo_rec.text);
    let direct_binding = direct_ergo
        .recovery()
        .artifact
        .binding()
        .expect("direct ergonomic binding");
    assert_eq!(
        direct_binding.text_bytes(),
        direct_ergo.recovery().text.len() as u64
    );
    assert_eq!(
        direct_binding.text_digest(),
        fnv1a_128_hex(&direct_ergo.recovery().text)
    );

    // 4. Conflict rejections: `SourceMap` and `expected_artifact` are both rejected up front.
    let sm_err = engine
        .recover_method_with_style(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_8,
            &method_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
            &mut default_budget(),
        )
        .expect_err("Ergonomic + SourceMap must fail");
    assert!(
        matches!(sm_err, Error::InvalidInput { ref code, .. } if code == "ergonomic_source_map_unsupported"),
        "unexpected error: {sm_err:?}"
    );

    let expected_err = engine
        .recover_target_with_style(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_8,
            &op_req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential()
                .with_kind(RecoveryEvidenceKind::RuleDetails)
                .with_expected_artifact(canon_binding),
            &mut default_budget(),
        )
        .expect_err("Ergonomic + expected_artifact must fail");
    assert!(
        matches!(expected_err, Error::InvalidInput { ref code, .. } if code == "ergonomic_source_map_unsupported"),
        "unexpected error: {expected_err:?}"
    );
}
