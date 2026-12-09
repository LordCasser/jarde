//! Public Engine end-to-end verification for large (> MAX_VALUE_DEPTH) linear array initializers
//! and out-of-order side-effect counterexample preservation.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::process::Command;
use std::slice;

const SOURCE: &str = r#"package probe;

import java.util.Arrays;

public final class LargeTableProbe {
    private static final byte[] TABLE = {
        -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
         0,  1,  2,  3,  4,  5,  6,  7,  8,  9, 10, 11, 12, 13, 14, 15,
        16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31
    };

    private static final StringBuilder LOG = new StringBuilder();

    private static int mark(int id) {
        LOG.append(id).append(',');
        return id * 10;
    }

    public static int[] outOfOrder() {
        int[] a = new int[3];
        a[2] = mark(1);
        a[0] = mark(2);
        a[1] = mark(3);
        return a;
    }

    public static void main(String[] args) {
        int sum = 0;
        for (int i = 0; i < TABLE.length; i++) {
            sum += TABLE[i];
        }
        System.out.println("len=" + TABLE.length + ",sum=" + sum + ",last=" + TABLE[47]);
        System.out.println("ooo=" + Arrays.toString(outOfOrder()) + ",log=" + LOG);
    }
}
"#;

#[test]
fn large_lookup_table_recovers_without_quotes_while_out_of_order_keeps_side_effect_order() {
    let scratch = ScratchDir::new("p0-large-array");
    let src_dir = scratch.path().join("src/probe");
    let orig_cls = scratch.path().join("orig");
    let recomp_src = scratch.path().join("recomp_src/probe");
    let recomp_cls = scratch.path().join("recomp");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&orig_cls).unwrap();
    fs::create_dir_all(&recomp_src).unwrap();
    fs::create_dir_all(&recomp_cls).unwrap();

    let src_file = src_dir.join("LargeTableProbe.java");
    fs::write(&src_file, SOURCE).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&orig_cls)
        .arg(&src_file)
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "javac orig failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );

    let orig_run = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(&orig_cls)
        .arg("probe.LargeTableProbe")
        .output()
        .expect("java orig");
    assert!(orig_run.status.success());
    let orig_stdout = String::from_utf8(orig_run.stdout).unwrap();

    let class_bytes = fs::read(orig_cls.join("probe/LargeTableProbe.class")).unwrap();
    let jar = store_jar(&[(b"probe/LargeTableProbe.class", &class_bytes)]);
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = open_snapshot(jar);
    let request = class_source_request(
        &snapshot,
        "probe/LargeTableProbe",
        EnvironmentPolicy::PlainJar,
    );
    let OperationOutcome::Performed(report) = engine
        .class_source(slice::from_ref(&snapshot), &request, &mut budget)
        .expect("class_source")
    else {
        panic!("expected performed class_source");
    };
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(
        !report.text.contains("@bytecode"),
        "48-element table must recover with zero @bytecode quotes:\n{}",
        report.text
    );
    assert!(
        report.text.contains("new byte[]{-1, -1"),
        "expected flat byte[] initializer:\n{}",
        report.text
    );

    let out_file = recomp_src.join("LargeTableProbe.java");
    fs::write(&out_file, &report.text).unwrap();
    let cc2 = Command::new(java_tool("javac"))
        .args(["--release", "8", "-d"])
        .arg(&recomp_cls)
        .arg(&out_file)
        .output()
        .expect("javac recomp");
    assert!(
        cc2.status.success(),
        "javac recomp failed:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&cc2.stderr),
        report.text
    );
    let recomp_run = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(&recomp_cls)
        .arg("probe.LargeTableProbe")
        .output()
        .expect("java recomp");
    assert!(recomp_run.status.success());
    let recomp_stdout = String::from_utf8(recomp_run.stdout).unwrap();
    assert_eq!(recomp_stdout, orig_stdout);
}
