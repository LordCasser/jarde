//! Public Engine end-to-end verification for Step 4 (P1.1) method-level recovery proofs:
//! 1. Early-return branch preceding a colliding `String` switch (`two_way_region` continuation).
//! 2. `try`/`catch` slot reuse when the catch parameter flows into general calls.
//! 3. Multi-type carried stack values across a ternary expression into `invokedynamic` concat.
//! 4. Instance-field `invokedynamic` string concatenation (`has_runtime_concat_operand`).

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::process::Command;
use std::slice;

const JAVA8_SOURCE: &str = r#"package probe;

public final class MethodUpgrades8 {
    public static int stringSwitchWithNullGuard(String s) {
        if (s == null) {
            return -9;
        }
        switch (s) {
            case "Aa":
                return 1;
            case "BB":
                return 2;
            case "ok":
                return 3;
            default:
                return 0;
        }
    }

    public static int catchSlotReuse(String a, String b) {
        int code;
        try {
            code = Integer.parseInt(a) - Integer.parseInt(b);
        } catch (NumberFormatException ex) {
            code = ex.getMessage().length();
        }
        return code;
    }

    public static void main(String[] args) {
        System.out.println("sw="
            + stringSwitchWithNullGuard(null) + ","
            + stringSwitchWithNullGuard("Aa") + ","
            + stringSwitchWithNullGuard("BB") + ","
            + stringSwitchWithNullGuard("ok") + ","
            + stringSwitchWithNullGuard("other"));
        System.out.println("catch="
            + catchSlotReuse("10", "3") + ","
            + catchSlotReuse("bad", "3"));
    }
}
"#;

const JAVA17_SOURCE: &str = r#"package probe;

public final class MethodUpgrades17 {
    private final String name;
    private final int score;

    public MethodUpgrades17(String name, int score) {
        this.name = name;
        this.score = score;
    }

    public String label() {
        return this.name + ":" + this.score;
    }

    public static void printSummary(String tag, int[] items) {
        System.out.println(tag + ":" + (items == null ? -1 : items.length) + ":" + tag.length());
    }

    public static void main(String[] args) {
        MethodUpgrades17 u = new MethodUpgrades17("alpha", 42);
        System.out.println("label=" + u.label());
        printSummary("none", null);
        printSummary("some", new int[]{1, 2, 3});
    }
}
"#;

fn run_roundtrip(name: &str, release: &str, target: SourceTarget, source: &str) {
    let scratch = ScratchDir::new(name);
    let src_dir = scratch.path().join("src/probe");
    let orig_cls = scratch.path().join("orig");
    let recomp_src = scratch.path().join("recomp_src/probe");
    let recomp_cls = scratch.path().join("recomp");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&orig_cls).unwrap();
    fs::create_dir_all(&recomp_src).unwrap();
    fs::create_dir_all(&recomp_cls).unwrap();

    let src_file = src_dir.join(format!("{name}.java"));
    fs::write(&src_file, source).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", release, "-g:none", "-d"])
        .arg(&orig_cls)
        .arg(&src_file)
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "javac orig failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );

    let fqcn = format!("probe.{name}");
    let orig_run = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(&orig_cls)
        .arg(&fqcn)
        .output()
        .expect("java orig");
    assert!(orig_run.status.success());
    let orig_stdout = String::from_utf8(orig_run.stdout).unwrap();

    let entry_path = format!("probe/{name}.class");
    let internal = format!("probe/{name}");
    let class_bytes = fs::read(orig_cls.join(&entry_path)).unwrap();
    let jar = store_jar(&[(entry_path.as_bytes(), &class_bytes)]);
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = open_snapshot(jar);
    let mut request = class_source_request(&snapshot, &internal, EnvironmentPolicy::PlainJar);
    request.source_target = target;
    let OperationOutcome::Performed(report) = engine
        .class_source(slice::from_ref(&snapshot), &request, &mut budget)
        .expect("class_source")
    else {
        panic!("expected performed class_source");
    };
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(
        !report.text.contains("@bytecode"),
        "{name} must recover with zero @bytecode quotes:\n{}",
        report.text
    );

    let out_file = recomp_src.join(format!("{name}.java"));
    fs::write(&out_file, &report.text).unwrap();
    let cc2 = Command::new(java_tool("javac"))
        .args(["--release", release, "-d"])
        .arg(&recomp_cls)
        .arg(&out_file)
        .output()
        .expect("javac recomp");
    assert!(
        cc2.status.success(),
        "javac recomp failed for {name}:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&cc2.stderr),
        report.text
    );
    let recomp_run = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(&recomp_cls)
        .arg(&fqcn)
        .output()
        .expect("java recomp");
    assert!(recomp_run.status.success());
    let recomp_stdout = String::from_utf8(recomp_run.stdout).unwrap();
    assert_eq!(recomp_stdout, orig_stdout);
}

#[test]
fn method_level_recovery_upgrades_roundtrip_without_quotes() {
    run_roundtrip("MethodUpgrades8", "8", SourceTarget::JAVA_8, JAVA8_SOURCE);
    run_roundtrip(
        "MethodUpgrades17",
        "17",
        SourceTarget::JAVA_17,
        JAVA17_SOURCE,
    );
}
