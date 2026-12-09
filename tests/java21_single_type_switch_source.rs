//! Public Engine acceptance for Java 21 single type arm switch source recovery.
//! Java 21 positive and negative inputs are compiled in ScratchDir; the Guard and NullArm
//! spellings are reused from the Java 21 fixture tree.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use jarde_reader::classfile::{LocalDebugTable, class_facts, method_code_facts};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const BASE: &str = "package probe12; public final class Singles { private Singles() {} static int select(Object x) { return switch (x) { case String text -> 4; default -> -1; }; } }";
const GUARD: &str =
    include_str!("../crates/jarde-java/tests/fixtures/java21-type-switch/Guard/Guard.java");
const NULL_ARM: &str =
    include_str!("../crates/jarde-java/tests/fixtures/java21-type-switch/NullArm/NullArm.java");
const GENERIC: &str = "package genericprobe; public final class Generic { static <T extends java.lang.Object & java.lang.Runnable> int f(T x) { return switch ((java.lang.Object) x) { case java.lang.String q -> 4; default -> -1; }; } static int matched(Object x) { return switch ((java.lang.Object) x) { case java.lang.String q -> 4; default -> -1; }; } }";
const INNER_LABEL: &str = "package probe; public class Labels { public static class Inner {} public static int select(Object x) { return switch (x) { case Inner a -> 4; default -> -1; }; } }";

fn compile(dir: &Path, sources: &[PathBuf], stage: &str) {
    compile_with_classpath(dir, sources, None, stage);
}

fn compile_with_classpath(dir: &Path, sources: &[PathBuf], classpath: Option<&Path>, stage: &str) {
    compile_java21(dir, sources, classpath, "-g", stage);
}

fn compile_java21(
    dir: &Path,
    sources: &[PathBuf],
    classpath: Option<&Path>,
    debug: &str,
    stage: &str,
) {
    let mut command = Command::new(java_tool("javac"));
    command.args(["--release", "21", debug, "-d"]).arg(dir);
    if let Some(classpath) = classpath {
        command.arg("-classpath").arg(classpath);
    }
    let output = command.args(sources).output().expect("javac starts");
    assert!(
        output.status.success(),
        "{stage}: javac failed\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn java(dir: &Path, class: &str, args: &[&str], stage: &str) -> String {
    let output = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg(class)
        .args(args)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "{stage}: java failed\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("UTF-8 output")
}

fn write_source(dir: &Path, file: &str, source: &str) -> PathBuf {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, source).unwrap();
    path
}

fn original(prefix: &str, source: &str, owner: &str) -> (ScratchDir, Vec<u8>, ArtifactSnapshot) {
    let scratch = ScratchDir::new(prefix);
    let owner_path = owner.replace('.', "/");
    let source_path = write_source(scratch.path(), &format!("{owner_path}.java"), source);
    compile(
        scratch.path(),
        &[source_path],
        "compile original Java 21 source",
    );
    let bytes = fs::read(scratch.path().join(format!("{owner_path}.class"))).unwrap();
    assert_eq!(
        u16::from_be_bytes([bytes[6], bytes[7]]),
        65,
        "original class must be major 65"
    );
    let entry = format!("{owner_path}.class");
    let jar = store_jar(&[(entry.as_bytes(), &bytes)]);
    let snapshot = open_snapshot(jar);
    (scratch, bytes, snapshot)
}

fn present(
    snapshot: &ArtifactSnapshot,
    class: &str,
    method: &str,
    descriptor: &str,
    target: SourceTarget,
) -> ClassSourceReport {
    let mut request = class_source_request(snapshot, class, EnvironmentPolicy::PlainJar);
    request.source_target = target;
    // The source target changes independently; the same selected physical class runs on Java 21.
    request.environment.profile.java_release = 21;
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).expect("bounded task budget"),
        )
        .expect("valid public source request")
    {
        OperationOutcome::Performed(report) => {
            assert!(
                report
                    .methods
                    .iter()
                    .any(|m| m.item.name.raw().0 == method.as_bytes()
                        && m.item.descriptor.raw().0 == descriptor.as_bytes()),
                "physical method {method}{descriptor} exists"
            );
            report
        }
        other => panic!("{class}: expected performed class source, got {other:?}"),
    }
}

fn member<'a>(
    report: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|m| {
            m.item.name.raw().0 == name.as_bytes()
                && m.item.descriptor.raw().0 == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("physical method {name}{descriptor} is retained"))
}

fn decoded_method(
    bytes: &[u8],
    name: &str,
    descriptor: &str,
) -> jarde_reader::classfile::MethodCodeFacts {
    let mut budget = task_budget(&[]).expect("reader budget");
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let header = facts
        .methods
        .iter()
        .find(|m| {
            m.name.raw().0 == name.as_bytes() && m.descriptor.raw().0 == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("decoded physical method {name}{descriptor}"));
    method_code_facts(bytes, header, &mut budget).expect("method code")
}

fn decoded_bcis(bytes: &[u8], name: &str, descriptor: &str) -> Vec<u32> {
    decoded_method(bytes, name, descriptor)
        .instructions
        .iter()
        .map(|instruction| instruction.bci)
        .collect()
}

fn assert_source_map(report: &ClassSourceReport, bytes: &[u8], name: &str, descriptor: &str) {
    let method = member(report, name, descriptor);
    let ClassSourceOutcome::Recovered {
        report: recovery, ..
    } = &method.outcome
    else {
        panic!("{name} must be recovered, got {:?}", method.outcome);
    };
    let origins: Vec<_> = recovery
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| {
            let origin = segment.origin();
            std::iter::once(origin.primary())
                .chain(origin.derived().iter())
                .collect::<Vec<_>>()
        })
        .collect();
    for bci in decoded_bcis(bytes, name, descriptor) {
        assert!(origins.iter().any(|origin| origin.bci() == bci && origin.method() == Some(&method.item.identity)),
            "source map must anchor physical {name}{descriptor} instruction BCI {bci} to its exact method identity");
    }
}

fn compile_emitted(report: &ClassSourceReport, emitted: &Path, class: &str) {
    let source = write_source(
        emitted,
        &format!("{}.java", class.replace('.', "/")),
        &report.text,
    );
    compile(
        emitted,
        &[source],
        "compile complete Engine emitted source under Java 21",
    );
}

#[test]
fn public_engine_emits_proved_switch_with_physical_sources_and_jvm_behavior() {
    let (_source_dir, bytes, snapshot) = original("java21-single-base", BASE, "probe12.Singles");
    let report = present(
        &snapshot,
        "probe12/Singles",
        "select",
        "(Ljava/lang/Object;)I",
        SourceTarget::JAVA_21,
    );
    let code = common::non_comment_text(&report.text);
    assert!(
        code.contains("case java.lang.String text -> 4") || code.contains("case String text -> 4"),
        "expected type pattern:\n{}",
        report.text
    );
    assert!(
        code.contains("default -> -1"),
        "expected independent default:\n{}",
        report.text
    );
    assert_source_map(&report, &bytes, "select", "(Ljava/lang/Object;)I");

    let driver = "package probe12; public class Driver { public static void main(String[] a) { System.out.println(Singles.select(\"s\")); System.out.println(Singles.select(new Object())); try { Singles.select(null); throw new AssertionError(\"null accepted\"); } catch (NullPointerException expected) { System.out.println(\"NPE\"); } } }";
    let original_dir = ScratchDir::new("java21-single-original-run");
    let original_path = write_source(original_dir.path(), "probe12/Singles.java", BASE);
    let driver_path = write_source(original_dir.path(), "probe12/Driver.java", driver);
    compile(
        original_dir.path(),
        &[original_path, driver_path],
        "compile original and behavior oracle",
    );
    assert_eq!(
        java(
            original_dir.path(),
            "probe12.Driver",
            &[],
            "original behavior"
        ),
        "4\n-1\nNPE\n"
    );

    let emitted = ScratchDir::new("java21-single-emitted");
    compile_emitted(&report, emitted.path(), "probe12/Singles");
    let driver_path = write_source(emitted.path(), "probe12/Driver.java", driver);
    compile_with_classpath(
        emitted.path(),
        &[driver_path],
        Some(emitted.path()),
        "compile driver against emitted class",
    );
    assert_eq!(
        java(
            emitted.path(),
            "probe12.Driver",
            &[],
            "verify emitted behavior"
        ),
        "4\n-1\nNPE\n"
    );

    let java17 = present(
        &snapshot,
        "probe12/Singles",
        "select",
        "(Ljava/lang/Object;)I",
        SourceTarget::JAVA_17,
    );
    let java17_code = common::non_comment_text(&java17.text);
    assert!(
        !java17_code.contains("case java.lang.String text ->")
            && !java17_code.contains("case String text ->"),
        "Java 17 source target must not emit Java 21 pattern syntax"
    );
    assert_eq!(
        member(&java17, "select", "(Ljava/lang/Object;)I")
            .item
            .identity,
        member(&report, "select", "(Ljava/lang/Object;)I")
            .item
            .identity,
        "source target preserves physical method identity"
    );
}

// This fixture has a single bootstrap entry, so its two u2 arguments end the attribute.
fn swap_array_labels(bytes: &[u8]) -> Vec<u8> {
    use jarde_reader::classfile::{bootstrap_methods, cp_class_name};

    let mut budget = task_budget(&[]).unwrap();
    let facts = class_facts(bytes, &mut budget).unwrap();
    let shell = facts
        .attributes
        .iter()
        .find(|a| a.name.raw().0 == b"BootstrapMethods")
        .unwrap();
    let rows = bootstrap_methods(bytes, shell, &facts.constant_pool, &mut budget).unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected only the type switch bootstrap")
    };
    let [first, second] = row.arguments.as_slice() else {
        panic!("expected two type switch labels")
    };
    assert_eq!(
        cp_class_name(&facts.constant_pool, *first).unwrap().0,
        b"[I"
    );
    assert_eq!(
        cp_class_name(&facts.constant_pool, *second).unwrap().0,
        b"[[J"
    );
    let end = usize::try_from(shell.content_span.start + shell.content_span.length).unwrap();
    let mut swapped = bytes.to_vec();
    swapped[end - 4..end].rotate_left(2);
    swapped
}

#[test]
fn primitive_array_switch_pair_preserves_order_origins_and_jvm_behavior() {
    use jarde_reader::classfile::ImmediateValue;

    let source = r#"public final class ArraysProbe {
        static int select(Object input) {
            return switch (input) {
                case int[] row -> 37;
                case long[][] grid -> 409;
                default -> -17;
            };
        }
    }"#;
    let driver = r#"public final class Driver {
        public static void main(String[] args) {
            for (Object input : new Object[]{new int[0], new long[0][], new int[0][], new short[0], "text"})
                System.out.println(ArraysProbe.select(input));
            try { ArraysProbe.select(null); throw new AssertionError("accepted null"); }
            catch (NullPointerException expected) { System.out.println("NPE"); }
        }
    }"#;
    let (original_dir, bytes, snapshot) = original("java21-array-pair", source, "ArraysProbe");
    let replay = |dir: &Path| {
        let main = write_source(dir, "Driver.java", driver);
        compile_with_classpath(dir, &[main], Some(dir), "compile array switch driver");
        java(dir, "Driver", &[], "verify array switch behavior")
    };
    let reference = replay(original_dir.path());
    assert_eq!(reference, "37\n409\n-17\n-17\n-17\nNPE\n");

    let descriptor = "(Ljava/lang/Object;)I";
    let report_for = |snapshot: &ArtifactSnapshot, target| {
        present(snapshot, "ArraysProbe", "select", descriptor, target)
    };
    let report = report_for(&snapshot, SourceTarget::JAVA_21);
    let method = member(&report, "select", descriptor);
    assert_eq!(method.item.identity.owner, report.class);
    let baseline = report_for(&snapshot, SourceTarget::JAVA_17);
    assert_eq!(
        member(&baseline, "select", descriptor).item.identity,
        method.item.identity
    );
    let baseline_code = common::non_comment_text(&baseline.text);
    assert!(
        !baseline_code.contains("case int[]") && !baseline_code.contains("case long[][]"),
        "{}",
        baseline.text
    );

    let swapped = swap_array_labels(&bytes);
    let swapped_snapshot = open_snapshot(store_jar(&[(b"ArraysProbe.class", &swapped)]));
    let refused = report_for(&swapped_snapshot, SourceTarget::JAVA_21);
    let ClassSourceOutcome::Recovered {
        report: refused_body,
        ..
    } = &member(&refused, "select", descriptor).outcome
    else {
        panic!("expected a report for the swapped method")
    };
    assert_ne!(refused_body.quality, jarde_jvm::ir::Quality::Structured);
    assert!(
        !common::non_comment_text(&refused_body.text).contains("return switch"),
        "{}",
        refused_body.text
    );

    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("expected a report for the original method")
    };
    assert_eq!(
        body.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        body.text
    );
    assert_source_map(&report, &bytes, "select", descriptor);
    let decoded = decoded_method(&bytes, "select", descriptor);
    let source_text = common::non_comment_text(&body.text);
    let mut remaining = source_text.as_str();
    for (arm, value) in [
        ("case int[] row", 37),
        ("case long[][] grid", 409),
        ("default", -17),
    ] {
        let clause = format!("{arm} -> {value};");
        remaining = remaining
            .split_once(&clause)
            .unwrap_or_else(|| panic!("missing ordered {clause} in {}", body.text))
            .1;
        let (instruction, _) = decoded
            .instructions
            .iter()
            .zip(decoded.operands())
            .find(|(_, op)| op.immediate == Some(ImmediateValue::Int(value)))
            .expect("javac integer result");
        let literal = value.to_string();
        assert!(
            body.source_map.segments().iter().any(|segment| {
                let anchor = segment.origin().primary();
                segment.text(&body.text) == literal
                    && anchor.bci() == instruction.bci
                    && anchor.method() == Some(&method.item.identity)
            }),
            "{arm} value {value} must map to physical result BCI {}",
            instruction.bci
        );
    }

    let emitted = ScratchDir::new("java21-array-pair-emitted");
    compile_emitted(&report, emitted.path(), "ArraysProbe");
    assert_eq!(replay(emitted.path()), reference);
}

// The two key/offset pairs end the decoded lookupswitch. Change only the first key.
fn rekey_null(
    bytes: &[u8],
    code: &jarde_reader::classfile::MethodCodeFacts,
    null_first: bool,
) -> Vec<u8> {
    use jarde_reader::classfile::SwitchOperands;

    let (site, pairs) = code
        .instructions
        .iter()
        .zip(code.operands())
        .find_map(|(site, op)| match &op.switch {
            Some(SwitchOperands::Lookup { pairs, .. }) => Some((site, pairs)),
            _ => None,
        })
        .expect("javac lookupswitch");
    let [(-1, null_target), (0, type_target)] = pairs.as_slice() else {
        panic!("expected separate null and type keys, got {pairs:?}")
    };
    assert_ne!(null_target, type_target);
    assert_eq!(null_target < type_target, null_first);
    let end = usize::try_from(site.span.start + site.span.length).unwrap();
    let key = end - pairs.len() * 8;
    assert_eq!(bytes[key..key + 4], (-1_i32).to_be_bytes());
    let mut changed = bytes.to_vec();
    changed[key..key + 4].copy_from_slice(&(-2_i32).to_be_bytes());
    changed
}

fn check_explicit_null(
    class: &str,
    name: &str,
    [null, matched, default]: [i32; 3],
    null_first: bool,
) {
    use jarde_reader::classfile::{ImmediateValue, LocalDebugTable};

    let null_arm = format!("case null -> {null};");
    let type_arm = format!("case int[] row -> {matched};");
    let arms = if null_first {
        format!("{null_arm} {type_arm}")
    } else {
        format!("{type_arm} {null_arm}")
    };
    let source = format!(
        "public final class {class} {{ static int {name}(Object x) {{ return switch (x) {{ {arms} default -> {default}; }}; }} }}"
    );
    let driver = format!(
        r#"public final class Driver {{
        public static void main(String[] args) {{
            for (Object x : new Object[]{{null, new int[0], new int[0][], "other"}})
                System.out.println({class}.{name}(x));
        }}
    }}"#
    );
    let scratch = ScratchDir::new("java21-explicit-null");
    let dir = scratch.path();
    let unit = write_source(dir, &format!("{class}.java"), &source);
    let main = write_source(dir, "Driver.java", &driver);
    compile_java21(
        dir,
        &[unit, main],
        None,
        "-g:none",
        "compile explicit null and driver",
    );
    let reference = java(dir, "Driver", &[], "original explicit null");
    assert_eq!(
        reference,
        format!("{null}\n{matched}\n{default}\n{default}\n")
    );

    let entry = format!("{class}.class");
    let bytes = fs::read(dir.join(&entry)).unwrap();
    assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), 65);
    let descriptor = "(Ljava/lang/Object;)I";
    let code = decoded_method(&bytes, name, descriptor);
    assert_eq!(code.debug(), &LocalDebugTable::Absent);
    let snapshot_for = |bytes: &[u8]| open_snapshot(store_jar(&[(entry.as_bytes(), bytes)]));
    let snapshot = snapshot_for(&bytes);
    let report_for =
        |snapshot: &ArtifactSnapshot, target| present(snapshot, class, name, descriptor, target);
    let report = report_for(&snapshot, SourceTarget::JAVA_21);
    let method = member(&report, name, descriptor);
    assert_eq!(method.item.identity.owner, report.class);
    let java17 = report_for(&snapshot, SourceTarget::JAVA_17);
    assert_eq!(
        member(&java17, name, descriptor).item.identity,
        method.item.identity
    );

    let changed = rekey_null(&bytes, &code, null_first);
    fs::write(dir.join(&entry), &changed).unwrap();
    assert_eq!(
        java(dir, "Driver", &[], "rekeyed null goes to default"),
        format!("{default}\n{matched}\n{default}\n{default}\n")
    );
    let rekeyed = report_for(&snapshot_for(&changed), SourceTarget::JAVA_21);
    for refused in [&java17, &rekeyed] {
        let ClassSourceOutcome::Recovered {
            report: fallback, ..
        } = &member(refused, name, descriptor).outcome
        else {
            panic!("expected fallback evidence for {class}.{name}")
        };
        assert!(
            !fallback.fallbacks.is_empty()
                || fallback
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "jre_lambda_bootstrap"),
            "missing refusal evidence for {class}.{name}: {}",
            fallback.text
        );
        let text = common::non_comment_text(&fallback.text);
        assert!(
            !text.contains("case null") && !text.contains("case int[]"),
            "{text}"
        );
    }

    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("missing recovery report for {class}.{name}")
    };
    let text = common::non_comment_text(&body.text);
    assert!(
        text.contains("return switch ("),
        "expected explicit-null return switch in {class}.{name}:\n{}",
        body.text
    );
    let null_site = text.find(&null_arm).expect("standalone null result");
    let type_site = text.find("case int[] ").expect("array type binding");
    let default_site = text
        .find(&format!("default -> {default};"))
        .expect("independent default");
    assert_eq!(null_site < type_site, null_first);
    assert!(null_site.max(type_site) < default_site);
    assert!(
        text[type_site..]
            .split_once(';')
            .unwrap()
            .0
            .ends_with(&format!(" -> {matched}"))
    );
    assert_source_map(&report, &bytes, name, descriptor);
    for value in [null, matched, default] {
        let literal = value.to_string();
        let start = body.text.find(&format!(" -> {literal};")).unwrap() + " -> ".len();
        let segment = body.source_map.covering(start).expect("mapped arm literal");
        assert_eq!(
            (segment.start(), segment.end()),
            (start, start + literal.len())
        );
        let (push, _) = code
            .instructions
            .iter()
            .zip(code.operands())
            .find(|(_, op)| op.immediate == Some(ImmediateValue::Int(value)))
            .expect("javac result push");
        let anchor = segment.origin().primary();
        assert_eq!(
            anchor.provenance(),
            jarde_java::source_map::Provenance::Direct
        );
        assert_eq!(anchor.bci(), push.bci);
        assert_eq!(anchor.method(), Some(&method.item.identity));
    }
    let emitted = ScratchDir::new("java21-explicit-null-emitted");
    compile_emitted(&report, emitted.path(), class);
    fs::copy(
        dir.join("Driver.class"),
        emitted.path().join("Driver.class"),
    )
    .unwrap();
    assert_eq!(
        java(emitted.path(), "Driver", &[], "recompiled explicit null"),
        reference
    );
}

#[test]
fn explicit_null_first_preserves_three_physical_paths() {
    check_explicit_null("Nullable", "select", [17, 29, -31], true);
}

#[test]
fn explicit_null_after_type_preserves_renamed_wider_paths() {
    check_explicit_null("Renamed", "choose", [1071, 2017, -3019], false);
}

#[test]
fn structural_variant_changes_owner_method_binding_and_constant_width_at_real_bcis() {
    let variant = BASE
        .replace("probe12", "renamed")
        .replace("Singles", "Renamed")
        .replace("select", "choose")
        .replace("String text", "CharSequence value")
        .replace("-> 4", "-> 1000")
        .replace("-> -1", "-> -200000");
    let (_dir, bytes, snapshot) = original("java21-single-variant", &variant, "renamed.Renamed");
    let descriptor = "(Ljava/lang/Object;)I";
    let report = present(
        &snapshot,
        "renamed/Renamed",
        "choose",
        descriptor,
        SourceTarget::JAVA_21,
    );
    let text = common::non_comment_text(&report.text);
    assert!(
        (text.contains("case java.lang.CharSequence ") || text.contains("case CharSequence "))
            && text.contains("-> 1000"),
        "variant must retain the type pattern and arm value:\n{}",
        report.text
    );
    assert!(
        text.contains("default -> -200000"),
        "variant default constant is retained:\n{}",
        report.text
    );
    assert_source_map(&report, &bytes, "choose", descriptor);

    let base_bcis = decoded_bcis(
        &original("java21-single-bci-base", BASE, "probe12.Singles").1,
        "select",
        descriptor,
    );
    let variant_bcis = decoded_bcis(&bytes, "choose", descriptor);
    assert_ne!(
        base_bcis, variant_bcis,
        "constant-width changes must move decoded BCIs"
    );

    let driver = "package renamed; public class Driver { public static void main(String[] a) { System.out.println(Renamed.choose(\"s\")); System.out.println(Renamed.choose(new Object())); try { Renamed.choose(null); throw new AssertionError(\"null accepted\"); } catch (NullPointerException expected) { System.out.println(\"NPE\"); } } }";
    let original = ScratchDir::new("java21-single-variant-original");
    let source_path = write_source(original.path(), "renamed/Renamed.java", &variant);
    let driver_path = write_source(original.path(), "renamed/Driver.java", driver);
    compile(
        original.path(),
        &[source_path, driver_path],
        "compile variant original and driver",
    );
    let expected = "1000\n-200000\nNPE\n";
    assert_eq!(
        java(
            original.path(),
            "renamed.Driver",
            &[],
            "variant original behavior"
        ),
        expected
    );
    let emitted = ScratchDir::new("java21-single-variant-emitted");
    compile_emitted(&report, emitted.path(), "renamed.Renamed");
    let driver_path = write_source(emitted.path(), "renamed/Driver.java", driver);
    compile_with_classpath(
        emitted.path(),
        &[driver_path],
        Some(emitted.path()),
        "compile variant driver against emitted class",
    );
    assert_eq!(
        java(
            emitted.path(),
            "renamed.Driver",
            &[],
            "variant emitted behavior"
        ),
        expected
    );
}

#[test]
fn generic_intersection_bound_keeps_selector_cast_and_behavior() {
    let descriptor = "(Ljava/lang/Object;)I";
    let (_dir, bytes, snapshot) =
        original("java21-single-generic", GENERIC, "genericprobe.Generic");
    let report = present(
        &snapshot,
        "genericprobe/Generic",
        "f",
        descriptor,
        SourceTarget::JAVA_21,
    );
    let text = common::non_comment_text(&report.text);
    assert!(
        text.contains("switch ((java.lang.Object) x)"),
        "selector cast must remain for Java type checking:\n{}",
        report.text
    );
    assert!(
        text.contains("case java.lang.String q -> 4") || text.contains("case String q -> 4"),
        "matching type arm remains present:\n{}",
        report.text
    );
    assert_source_map(&report, &bytes, "f", descriptor);

    let driver = "package genericprobe; public final class Driver { static final class Task implements Runnable { public void run() {} } public static void main(String[] a) { System.out.println(Generic.matched(\"s\")); System.out.println(Generic.f(new Task())); try { Generic.f(null); throw new AssertionError(\"null accepted\"); } catch (NullPointerException expected) { System.out.println(\"NPE\"); } } }";
    let original = ScratchDir::new("java21-single-generic-original");
    let source_path = write_source(original.path(), "genericprobe/Generic.java", GENERIC);
    let driver_path = write_source(original.path(), "genericprobe/Driver.java", driver);
    compile(
        original.path(),
        &[source_path, driver_path],
        "compile generic source and behavior oracle",
    );
    let expected = "4\n-1\nNPE\n";
    assert_eq!(
        java(
            original.path(),
            "genericprobe.Driver",
            &[],
            "generic original behavior"
        ),
        expected
    );

    let emitted = ScratchDir::new("java21-single-generic-emitted");
    compile_emitted(&report, emitted.path(), "genericprobe.Generic");
    let driver_path = write_source(emitted.path(), "genericprobe/Driver.java", driver);
    compile_with_classpath(
        emitted.path(),
        &[driver_path],
        Some(emitted.path()),
        "compile generic driver against emitted class",
    );
    assert_eq!(
        java(
            emitted.path(),
            "genericprobe.Driver",
            &[],
            "generic emitted behavior"
        ),
        expected
    );
}

#[test]
fn javac_21_guard_followed_by_same_type_recovers_with_identical_behavior() {
    let source = GUARD.replace("package probe12;", "package guardedPair;");
    let descriptor = "(Ljava/lang/Object;)I";
    let (orig_dir, _bytes, snapshot) =
        original("java21-guarded-pair", &source, "guardedPair.Guard");
    let report = present(
        &snapshot,
        "guardedPair/Guard",
        "select",
        descriptor,
        SourceTarget::JAVA_21,
    );
    let body = recovered(&report, "select", descriptor);
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    let code = common::non_comment_text(&body.text);
    assert!(
        code.contains("when") && code.contains("isEmpty()"),
        "expected guarded switch recovery:\n{}",
        body.text
    );
    let driver = r#"package guardedPair;
    public final class Driver {
        public static void main(String[] args) {
            for (Object o : new Object[]{"", "hi", 42})
                System.out.println(guardedPair.Guard.select(o));
            try { guardedPair.Guard.select(null); throw new AssertionError("accepted null"); }
            catch (NullPointerException expected) { System.out.println("NPE"); }
        }
    }"#;
    let replay = |dir: &Path| {
        let main = write_source(dir, "guardedPair/Driver.java", driver);
        compile_with_classpath(dir, &[main], Some(dir), "compile guarded pair driver");
        java(
            dir,
            "guardedPair.Driver",
            &[],
            "verify guarded pair behavior",
        )
    };
    let expected = replay(orig_dir.path());
    assert_eq!(expected, "1\n4\n-1\nNPE\n");
    let emitted = ScratchDir::new("java21-guarded-pair-emitted");
    compile_emitted(&report, emitted.path(), "guardedPair/Guard");
    assert_eq!(replay(emitted.path()), expected);
}

#[test]
fn debug_null_arm_preserves_order_binding_and_three_results() {
    let (dir, _, snapshot) = original("java21-debug-null", NULL_ARM, "probe12.NullArm");
    let driver = r#"package probe12;
        public final class Driver {
            public static void main(String[] args) {
                for (Object x : new Object[]{null, "match", new Object()})
                    System.out.println(NullArm.select(x));
            }
        }"#;
    let replay = |dir: &Path| {
        let main = write_source(dir, "probe12/Driver.java", driver);
        compile_with_classpath(dir, &[main], Some(dir), "compile debug null driver");
        java(dir, "probe12.Driver", &[], "verify debug null paths")
    };
    let reference = replay(dir.path());
    assert_eq!(reference, "2\n4\n-1\n");

    let descriptor = "(Ljava/lang/Object;)I";
    let report = present(
        &snapshot,
        "probe12/NullArm",
        "select",
        descriptor,
        SourceTarget::JAVA_21,
    );
    let text = common::non_comment_text(&member(&report, "select", descriptor).text);
    let (_, arms) = text
        .split_once("case null -> 2;")
        .unwrap_or_else(|| panic!("missing independent null result in NullArm.select:\n{text}"));
    let (_, after_type) = arms
        .split_once("case java.lang.String text -> 4;")
        .or_else(|| arms.split_once("case String text -> 4;"))
        .expect("String pattern retains its debug binding after the null arm");
    assert!(after_type.contains("default -> -1;"), "{text}");
    let emitted = ScratchDir::new("java21-debug-null-emitted");
    compile_emitted(&report, emitted.path(), "probe12.NullArm");
    assert_eq!(replay(emitted.path()), reference);
}

#[test]
fn single_class_nested_label_is_not_emitted_without_its_member_type() {
    let scratch = ScratchDir::new("java21-single-inner-label");
    let source = write_source(scratch.path(), "probe/Labels.java", INNER_LABEL);
    compile(
        scratch.path(),
        &[source],
        "compile standalone Java 21 source",
    );
    let bytes = fs::read(scratch.path().join("probe/Labels.class")).unwrap();
    let snapshot = open_snapshot(bytes);
    let descriptor = "(Ljava/lang/Object;)I";
    let mut request =
        class_source_request(&snapshot, "probe/Labels", EnvironmentPolicy::SingleClass);
    request.source_target = SourceTarget::JAVA_21;
    request.environment.profile.java_release = 21;
    let report = match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).expect("bounded task budget"),
        )
        .expect("valid public source request")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("standalone Labels class must be performed, got {other:?}"),
    };
    let method = member(&report, "select", descriptor);
    let ClassSourceOutcome::Recovered {
        report: recovery, ..
    } = &method.outcome
    else {
        panic!("Engine must attempt the standalone select method");
    };
    assert!(
        !recovery.text.contains("return switch"),
        "member referencing absent probe.Labels.Inner must not be emitted as a switch return:\n{}",
        recovery.text
    );
    assert!(
        !recovery.fallbacks.is_empty()
            || recovery
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "jre_lambda_bootstrap"),
        "refused member must carry existing fallback evidence, got fallbacks={:?}, diagnostics={:?}",
        recovery.fallbacks,
        recovery.diagnostics
    );
}

/// One real `javac --release 21 -g:none` single-guard shape.
///
/// The selector is the checked `Object`, the only label is `String`, and the guard is that
/// binding's `isEmpty()`. Names, result widths, and local instruction widths differ between the
/// two shapes; bytecode indexes are read back from the class, never written as literals.
struct SingleGuard {
    source: &'static str,
    class_file: &'static str,
    internal: &'static str,
    binary: &'static str,
    method: &'static str,
    descriptor: &'static str,
    matched: i32,
    other: i32,
    invoke: &'static str,
    argument_prefix: &'static str,
}

const ONE_GUARD: SingleGuard = SingleGuard {
    source: "public final class OneGuard { private OneGuard() {} public static int select(Object value) { return switch (value) { case String s when s.isEmpty() -> 317; default -> -1219; }; } }",
    class_file: "OneGuard.class",
    internal: "OneGuard",
    binary: "OneGuard",
    method: "select",
    descriptor: "(Ljava/lang/Object;)I",
    matched: 317,
    other: -1219,
    invoke: "OneGuard.select",
    argument_prefix: "",
};

const WIDE_GUARD: SingleGuard = SingleGuard {
    source: "package renamed; public final class Wider { private Wider() {} public static int choose(int a, int b, int c, int d, Object input) { return switch (input) { case String label when label.isEmpty() -> 4; default -> 100000; }; } }",
    class_file: "renamed/Wider.class",
    internal: "renamed/Wider",
    binary: "renamed.Wider",
    method: "choose",
    descriptor: "(IIIILjava/lang/Object;)I",
    matched: 4,
    other: 100000,
    invoke: "renamed.Wider.choose",
    argument_prefix: "1, 2, 3, 4, ",
};

struct GuardSites {
    dispatch_bci: u32,
    block_entries: Vec<u32>,
    receiver_bci: u32,
    guard_bci: u32,
    control_bci: u32,
    restart_bci: u32,
    matched_bci: u32,
    other_bci: u32,
    return_bci: u32,
    restart_value: i32,
    selector_width: u32,
    matched_width: u32,
    other_width: u32,
}

fn guard_shapes() -> [&'static SingleGuard; 2] {
    [&ONE_GUARD, &WIDE_GUARD]
}

fn compile_debugless(dir: &Path, sources: &[PathBuf], classpath: Option<&Path>, stage: &str) {
    compile_java21(dir, sources, classpath, "-g:none", stage);
}

fn driver_source(program: &SingleGuard) -> String {
    let package = program
        .binary
        .rsplit_once('.')
        .map_or(String::new(), |(pkg, _)| format!("package {pkg};\n"));
    format!(
        "{package}public final class Driver {{\n\
            public static void main(String[] args) {{\n\
                probe(\"empty\", \"\");\n\
                probe(\"nonempty\", \"x\");\n\
                probe(\"nonstring\", Integer.valueOf(7));\n\
                probe(\"null\", null);\n\
            }}\n\
            static void probe(String label, Object value) {{\n\
                try {{ System.out.println(label + \"=\" + {invoke}({prefix}value)); }}\n\
                catch (Throwable thrown) {{ System.out.println(label + \"=\" + thrown.getClass().getName()); }}\n\
            }}\n\
        }}\n",
        invoke = program.invoke,
        prefix = program.argument_prefix,
    )
}

fn expected_guard_lines(program: &SingleGuard, nonempty: &str) -> String {
    format!(
        "empty={}\nnonempty={nonempty}\nnonstring={}\nnull=java.lang.NullPointerException\n",
        program.matched, program.other
    )
}

fn feature_version(java: &Path) -> Option<u32> {
    let output = Command::new(java).arg("-version").output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let rest = text.split("version \"").nth(1)?;
    let token = rest.split(['"', ' ', '_']).next()?;
    let mut parts = token.split('.');
    let first = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn push_jdk_home(homes: &mut Vec<PathBuf>, path: PathBuf) {
    for candidate in [path.clone(), path.join("Contents/Home")] {
        if candidate.join("bin/java").is_file() && candidate.join("bin/javac").is_file() {
            homes.push(candidate);
            return;
        }
    }
}

/// JDKs that can execute a major-65 class. JDK 8 and 17 are installed here and are not usable.
fn capable_jdk_homes() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    for key in ["JARDE_TEST_JAVA_HOME", "JAVA_HOME"] {
        if let Some(value) = std::env::var_os(key) {
            push_jdk_home(&mut homes, PathBuf::from(value));
        }
    }
    if let Ok(output) = Command::new("/usr/libexec/java_home").arg("-V").output() {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        for line in text.lines() {
            if let Some(path) = line
                .rsplit(" /")
                .next()
                .filter(|path| path.starts_with('/'))
            {
                push_jdk_home(&mut homes, PathBuf::from(path.trim()));
            }
        }
    }
    for root in ["/opt/homebrew/opt", "/usr/local/opt"] {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name == "openjdk" || name.starts_with("openjdk@") {
                push_jdk_home(&mut homes, entry.path());
            }
        }
    }
    for root in [
        PathBuf::from("/Library/Java/JavaVirtualMachines"),
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Library/Java/JavaVirtualMachines"))
            .unwrap_or_default(),
    ] {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            push_jdk_home(&mut homes, entry.path());
        }
    }
    let mut capable = Vec::new();
    for home in homes {
        let java = home.join("bin/java");
        let Ok(canonical) = java.canonicalize() else {
            continue;
        };
        if feature_version(&canonical).is_some_and(|version| version >= 21)
            && !capable.iter().any(|(_, seen)| seen == &canonical)
        {
            capable.push((home, canonical));
        }
    }
    assert!(
        !capable.is_empty(),
        "at least one JDK that can run Java 21 class files must be installed"
    );
    capable.into_iter().map(|(home, _)| home).collect()
}

fn run_with_java(java: &Path, dir: &Path, class: &str, stage: &str) -> String {
    let output = Command::new(java)
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg(class)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "{stage}: {} failed\n{}",
        java.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("UTF-8 output")
}

fn compile_with_javac(
    javac: &Path,
    dir: &Path,
    sources: &[PathBuf],
    classpath: Option<&Path>,
    stage: &str,
) {
    let mut command = Command::new(javac);
    command.args(["--release", "21", "-g:none", "-d"]).arg(dir);
    if let Some(classpath) = classpath {
        command.arg("-classpath").arg(classpath);
    }
    let output = command.args(sources).output().expect("javac starts");
    assert!(
        output.status.success(),
        "{stage}: {} failed\n{}",
        javac.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn compile_guard(program: &SingleGuard) -> (ScratchDir, Vec<u8>, ArtifactSnapshot) {
    let scratch = ScratchDir::new("java21-one-guard");
    let source_file = program.class_file.replace(".class", ".java");
    let source = write_source(scratch.path(), &source_file, program.source);
    compile_debugless(
        scratch.path(),
        &[source],
        None,
        "compile debugless Java 21 single guard",
    );
    let bytes = fs::read(scratch.path().join(program.class_file)).unwrap();
    assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), 65);
    let code = decoded_method(&bytes, program.method, program.descriptor);
    assert_eq!(code.debug(), &LocalDebugTable::Absent);
    let snapshot = open_snapshot(store_jar(&[(
        program.class_file.as_bytes(),
        bytes.as_slice(),
    )]));
    (scratch, bytes, snapshot)
}

fn pool_entry(pool: &[CpEntryFacts], index: u16) -> &CpEntryFacts {
    pool.iter()
        .find(|entry| entry.index == index)
        .unwrap_or_else(|| panic!("constant pool index {index} is present"))
}

fn method_parts(pool: &[CpEntryFacts], index: u16) -> Option<(&[u8], &[u8], &[u8])> {
    match &pool_entry(pool, index).kind {
        CpEntryKind::MethodRef {
            owner,
            name,
            descriptor,
            ..
        }
        | CpEntryKind::InterfaceMethodRef {
            owner,
            name,
            descriptor,
            ..
        } => Some((
            owner.0.as_slice(),
            name.0.as_slice(),
            descriptor.0.as_slice(),
        )),
        _ => None,
    }
}

fn instruction_at<'a>(
    pairs: &'a [(&'a InstructionFact, &'a InstructionOperands)],
    bci: u32,
) -> (&'a InstructionFact, &'a InstructionOperands) {
    pairs
        .iter()
        .copied()
        .find(|(fact, _)| fact.bci == bci)
        .unwrap_or_else(|| panic!("decoded instruction at method BCI {bci}"))
}

fn branch_target(fact: &InstructionFact, operands: &InstructionOperands) -> u32 {
    let offset = operands.branch_offset.expect("decoded branch offset");
    u32::try_from(i64::from(fact.bci) + i64::from(offset)).expect("branch target fits")
}

fn locate_guard(program: &SingleGuard, bytes: &[u8]) -> (MethodCodeFacts, GuardSites) {
    let mut budget = task_budget(&[]).expect("reader budget");
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let code = decoded_method(bytes, program.method, program.descriptor);
    let pairs: Vec<_> = code.instructions.iter().zip(code.operands()).collect();
    let require_non_null = pairs.iter().filter(|(fact, _)| {
        fact.constant_pool_index.is_some_and(|index| {
            method_parts(&facts.constant_pool, index)
                == Some((
                    b"java/util/Objects".as_slice(),
                    b"requireNonNull".as_slice(),
                    b"(Ljava/lang/Object;)Ljava/lang/Object;".as_slice(),
                ))
        })
    });
    assert_eq!(require_non_null.count(), 1, "one selector null check");

    let type_switches: Vec<_> = pairs
        .iter()
        .enumerate()
        .filter(|(_, (fact, _))| {
            fact.constant_pool_index.is_some_and(|index| {
                matches!(
                    &pool_entry(&facts.constant_pool, index).kind,
                    CpEntryKind::InvokeDynamic { name, descriptor, .. }
                        if name.0.as_slice() == b"typeSwitch"
                            && descriptor.0.as_slice() == b"(Ljava/lang/Object;I)I"
                )
            })
        })
        .map(|(index, _)| index)
        .collect();
    let [indy] = type_switches.as_slice() else {
        panic!("expected one typeSwitch, found {}", type_switches.len());
    };
    let indy_index = pairs[*indy].0.constant_pool_index.unwrap();
    let CpEntryKind::InvokeDynamic {
        bootstrap_method_attr_index,
        ..
    } = pool_entry(&facts.constant_pool, indy_index).kind
    else {
        unreachable!("typeSwitch entry");
    };
    let shell = facts
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"BootstrapMethods")
        .expect("bootstrap methods");
    let rows = bootstrap_methods(bytes, shell, &facts.constant_pool, &mut budget)
        .expect("bootstrap methods decode");
    let row = &rows[usize::from(bootstrap_method_attr_index)];
    let [label] = row.arguments.as_slice() else {
        panic!("expected one type label, found {:?}", row.arguments);
    };
    assert_eq!(
        cp_class_name(&facts.constant_pool, *label).unwrap().0,
        b"java/lang/String"
    );

    let selector = pairs[indy - 2];
    let restart_load = pairs[indy - 1];
    let selector_local = selector.1.local.expect("selector load").index;
    let restart_local = restart_load.1.local.expect("restart load").index;
    assert_ne!(selector_local, restart_local);
    let loop_head = selector.0.bci;

    let guards: Vec<_> = pairs
        .iter()
        .enumerate()
        .filter(|(_, (fact, _))| {
            fact.constant_pool_index.is_some_and(|index| {
                method_parts(&facts.constant_pool, index)
                    == Some((
                        b"java/lang/String".as_slice(),
                        b"isEmpty".as_slice(),
                        b"()Z".as_slice(),
                    ))
            })
        })
        .map(|(index, _)| index)
        .collect();
    let [guard] = guards.as_slice() else {
        panic!("expected one isEmpty guard, found {}", guards.len());
    };
    let receiver = pairs[guard - 1];
    assert!(receiver.1.local.is_some(), "guard reads its binding");
    let control = pairs[guard + 1];
    let control_target = branch_target(control.0, control.1);
    let control_fallthrough = control.0.bci + control.0.width;

    let restart_sequence = |entry: u32| -> Option<(u32, i32)> {
        let (push, push_op) = instruction_at(&pairs, entry);
        let Some(ImmediateValue::Int(value)) = push_op.immediate else {
            return None;
        };
        if push.width != 1 {
            return None;
        }
        let store_at = pairs
            .iter()
            .position(|(fact, _)| fact.bci == entry)
            .unwrap()
            + 1;
        let store = pairs[store_at];
        if store.1.local.map(|local| local.index) != Some(restart_local) {
            return None;
        }
        let jump = pairs[store_at + 1];
        (branch_target(jump.0, jump.1) == loop_head).then_some((push.bci, value))
    };
    let ((restart_bci, restart_value), matched_entry) = restart_sequence(control_fallthrough)
        .map(|restart| (restart, control_target))
        .or_else(|| restart_sequence(control_target).map(|restart| (restart, control_fallthrough)))
        .expect("guard's false edge restarts once");

    let switches: Vec<_> = pairs
        .iter()
        .filter(|(_, operands)| matches!(operands.switch, Some(SwitchOperands::Lookup { .. })))
        .collect();
    let [(switch_fact, switch_op)] = switches.as_slice() else {
        panic!("expected one lookupswitch");
    };
    let Some(SwitchOperands::Lookup {
        pairs: arms,
        default_offset,
    }) = &switch_op.switch
    else {
        unreachable!("lookupswitch");
    };
    let [(0, type_offset)] = arms.as_slice() else {
        panic!("expected only key 0, found {arms:?}");
    };
    let type_arm = branch_target_from(switch_fact, *type_offset);
    let (matched, matched_op) = instruction_at(&pairs, matched_entry);
    assert_eq!(
        matched_op.immediate,
        Some(ImmediateValue::Int(program.matched))
    );
    let other_entry = branch_target_from(switch_fact, *default_offset);
    assert_ne!(
        type_arm, other_entry,
        "type label and default are different arms"
    );
    let (other, other_op) = instruction_at(&pairs, other_entry);
    assert_eq!(other_op.immediate, Some(ImmediateValue::Int(program.other)));
    let matched_goto = pairs[pairs
        .iter()
        .position(|(fact, _)| fact.bci == matched.bci)
        .unwrap()
        + 1];
    let other_goto = pairs[pairs
        .iter()
        .position(|(fact, _)| fact.bci == other.bci)
        .unwrap()
        + 1];
    let return_bci = branch_target(matched_goto.0, matched_goto.1);
    assert_eq!(branch_target(other_goto.0, other_goto.1), return_bci);
    let (ret, ret_op) = instruction_at(&pairs, return_bci);
    assert!(
        ret_op.immediate.is_none()
            && ret_op.local.is_none()
            && ret_op.branch_offset.is_none()
            && ret_op.switch.is_none()
    );
    assert_eq!(ret.width, 1);

    let sites = GuardSites {
        dispatch_bci: switch_fact.bci,
        block_entries: {
            let mut entries = vec![
                pairs[0].0.bci,
                loop_head,
                type_arm,
                restart_bci,
                matched_entry,
                other_entry,
                return_bci,
            ];
            entries.sort_unstable();
            entries
        },
        receiver_bci: receiver.0.bci,
        guard_bci: pairs[*guard].0.bci,
        control_bci: control.0.bci,
        restart_bci,
        matched_bci: matched.bci,
        other_bci: other.bci,
        return_bci,
        restart_value,
        selector_width: selector.0.width,
        matched_width: matched.width,
        other_width: other.width,
    };
    (code, sites)
}

fn branch_target_from(fact: &InstructionFact, offset: i32) -> u32 {
    u32::try_from(i64::from(fact.bci) + i64::from(offset)).expect("switch target fits")
}

fn code_byte_index(code: &MethodCodeFacts, bci: u32) -> usize {
    let fact = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == bci)
        .unwrap_or_else(|| panic!("decoded instruction at method BCI {bci}"));
    let start = code.code_span.start + u64::from(fact.bci);
    assert_eq!(start, fact.span.start, "BCI is method-relative inside Code");
    assert_eq!(u64::from(fact.width), fact.span.length);
    usize::try_from(start).unwrap()
}

fn iconst_opcode(code: &MethodCodeFacts, value: i32) -> u8 {
    let (fact, _) = code
        .instructions
        .iter()
        .zip(code.operands())
        .find(|(fact, operands)| {
            fact.width == 1 && operands.immediate == Some(ImmediateValue::Int(value))
        })
        .unwrap_or_else(|| panic!("width-1 constant {value} is present in this method"));
    fact.opcode
}

fn assert_restart_value(program: &SingleGuard, bytes: &[u8], value: i32) {
    let (_, sites) = locate_guard(program, bytes);
    assert_eq!(sites.restart_value, value);
}

fn patch_restart(program: &SingleGuard, bytes: &[u8]) -> Vec<u8> {
    let (code, sites) = locate_guard(program, bytes);
    assert_eq!(
        sites.restart_value, 1,
        "javac restarts a failed guard at index 1"
    );
    let zero = iconst_opcode(&code, 0);
    let one = iconst_opcode(&code, 1);
    assert_eq!(
        one,
        zero + 1,
        "iconst opcodes are contiguous in this method"
    );
    let index = code_byte_index(&code, sites.restart_bci);
    assert_eq!(bytes[index], one);
    let fact = code
        .instructions
        .iter()
        .find(|fact| fact.bci == sites.restart_bci)
        .unwrap();
    assert_eq!(fact.width, 1, "restart edit is one instruction");
    let mut patched = bytes.to_vec();
    patched[index] = zero + 2;
    assert_eq!(
        bytes.iter().zip(&patched).filter(|(a, b)| a != b).count(),
        1
    );
    assert_restart_value(program, &patched, 2);
    patched
}

fn recovered<'a>(
    report: &'a ClassSourceReport,
    method: &str,
    descriptor: &str,
) -> &'a RecoveryReport {
    let ClassSourceOutcome::Recovered { report, .. } = &member(report, method, descriptor).outcome
    else {
        panic!("{method} must produce a recovery report");
    };
    report
}

fn assert_baseline_guard_fallback(report: &ClassSourceReport, method: &str, descriptor: &str) {
    let body = recovered(report, method, descriptor);
    assert_eq!(body.quality, Quality::Fallback, "{}", body.text);
    assert_eq!(
        body.fallbacks,
        ["jre_region_loop_shape", "jre_region_uncovered_blocks"]
    );
    assert!(
        body.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "jre_region_loop_shape")
    );
    assert!(
        body.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "jre_region_uncovered_blocks")
    );
    let code = common::non_comment_text(&body.text);
    assert!(!code.contains("when"), "{code}");
    assert!(!code.contains("return switch"), "{code}");
    assert!(body.proof_obligations.iter().all(|obligation| {
        obligation.rule.rule() != "switch" || obligation.outcome != ProofObligationOutcome::Proved
    }));
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn guard_binding(flat: &str, program: &SingleGuard) -> String {
    let when_at = flat.find(" when ").unwrap_or_else(|| {
        panic!(
            "supported single String guard was not recovered for {}::{}",
            program.binary, program.method
        )
    });
    let case_at = flat[..when_at]
        .rfind("case ")
        .unwrap_or_else(|| panic!("type pattern missing before when in {}", program.binary));
    let type_and_binding = flat[case_at + "case ".len()..when_at].trim();
    let split = type_and_binding.rfind(|ch: char| !(ch == '_' || ch.is_ascii_alphanumeric()));
    let (type_name, binding) = match split {
        Some(index) => (
            type_and_binding[..index].trim(),
            &type_and_binding[index + 1..],
        ),
        None => ("", type_and_binding),
    };
    assert!(
        type_name == "String" || type_name == "java.lang.String",
        "single String label, got {type_name:?} in {flat}"
    );
    assert!(!binding.is_empty(), "pattern binding is named");
    let call = format!("{binding}.isEmpty()");
    let after = flat[when_at + " when ".len()..].trim_start();
    assert!(
        after.starts_with(&call),
        "guard must use the same binding {binding}: {flat}"
    );
    let after_call = after[call.len()..].trim_start();
    assert!(after_call.starts_with("->"), "{flat}");
    let matched = program.matched.to_string();
    let after_arrow = after_call[2..].trim_start();
    assert!(after_arrow.starts_with(&matched), "{flat}");
    let after_matched = &after_arrow[matched.len()..];
    assert!(
        after_matched
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_ascii_digit()),
        "{flat}"
    );
    let default_clause = format!("default -> {}", program.other);
    let default_at = flat
        .find(&default_clause)
        .unwrap_or_else(|| panic!("missing {default_clause} in {flat}"));
    assert!(default_at > when_at, "{flat}");
    assert!(
        !flat[default_at + default_clause.len()..].starts_with(|ch: char| ch.is_ascii_digit()),
        "{flat}"
    );
    assert_eq!(
        flat.split("case ").count(),
        2,
        "only one type label: {flat}"
    );
    assert!(!flat.contains("case null"), "{flat}");
    binding.to_owned()
}

fn assert_direct_anchor(body: &RecoveryReport, method: &PhysicalMethodId, bci: u32, text_is: &str) {
    let anchored = body.source_map.direct_of_bci(bci);
    assert!(
        anchored.iter().any(|segment| {
            let origin = segment.origin().primary();
            origin.provenance() == jarde_java::source_map::Provenance::Direct
                && origin.method() == Some(method)
                && segment.text(&body.text) == text_is
        }),
        "direct origin for {text_is:?} must be decoded BCI {bci}"
    );
}

fn assert_derived_anchor(body: &RecoveryReport, method: &PhysicalMethodId, bci: u32) {
    assert!(
        body.source_map.derived_of_bci(bci).iter().any(|segment| {
            segment.origin().derived().iter().any(|origin| {
                origin.bci() == bci
                    && origin.provenance() == jarde_java::source_map::Provenance::Derived
                    && origin.method() == Some(method)
            })
        }),
        "decoded BCI {bci} must be retained as a derived origin"
    );
}

fn assert_recovered_guard(program: &SingleGuard, bytes: &[u8], report: &ClassSourceReport) {
    let (code, sites) = locate_guard(program, bytes);
    let method = member(report, program.method, program.descriptor);
    let body = recovered(report, program.method, program.descriptor);
    let flat = collapse_ws(&common::non_comment_text(&body.text));
    assert!(
        flat.contains(" when "),
        "supported single String guard was not recovered (quality={:?}, fallbacks={:?}):\n{}",
        body.quality,
        body.fallbacks,
        body.text
    );
    let binding = guard_binding(&flat, program);
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    assert!(body.fallbacks.is_empty(), "{:?}", body.fallbacks);
    let [region] = body.regions.as_slice() else {
        panic!(
            "expected one complete guarded-switch region, got {:?}",
            body.regions
        );
    };
    assert!(region.structured);
    assert_eq!(region.bci, sites.block_entries[0]);
    assert_eq!(region.blocks, sites.block_entries);
    let rule = region.rule.as_ref().expect("guarded region owns a rule");
    assert_eq!(rule.rule(), "switch");
    let proof = body
        .proof_obligations
        .iter()
        .find(|record| &record.rule == rule)
        .expect("a proved guard has a switch obligation");
    assert_eq!(proof.outcome, ProofObligationOutcome::Proved);
    assert_eq!(proof.bci, Some(sites.dispatch_bci));
    assert_eq!(proof.method.as_ref(), Some(&method.item.identity));
    assert_eq!(
        proof.positions,
        code.instructions.iter().map(|i| i.bci).collect::<Vec<_>>()
    );
    assert_direct_anchor(body, &method.item.identity, sites.receiver_bci, &binding);
    assert_direct_anchor(
        body,
        &method.item.identity,
        sites.guard_bci,
        &format!("{binding}.isEmpty()"),
    );
    assert_direct_anchor(
        body,
        &method.item.identity,
        sites.matched_bci,
        &program.matched.to_string(),
    );
    assert_direct_anchor(
        body,
        &method.item.identity,
        sites.other_bci,
        &program.other.to_string(),
    );
    assert_derived_anchor(body, &method.item.identity, sites.control_bci);
    assert_derived_anchor(body, &method.item.identity, sites.restart_bci);
    assert!(
        body.source_map
            .direct_of_bci(sites.return_bci)
            .iter()
            .any(
                |segment| segment.origin().primary().method() == Some(&method.item.identity)
                    && segment
                        .text(&body.text)
                        .trim_start()
                        .starts_with("return switch")
            )
    );
    assert_source_map(report, bytes, program.method, program.descriptor);

    let homes = capable_jdk_homes();
    let expected = expected_guard_lines(program, &program.other.to_string());
    for home in homes {
        let emitted = ScratchDir::new("java21-one-guard-emitted");
        let source = write_source(
            emitted.path(),
            &program.class_file.replace(".class", ".java"),
            &report.text,
        );
        let javac = home.join("bin/javac");
        let java = home.join("bin/java");
        compile_with_javac(
            &javac,
            emitted.path(),
            &[source],
            None,
            "recompile emitted single guard in an isolated directory",
        );
        let (driver_rel, main) = driver_class(program);
        let driver = write_source(emitted.path(), &driver_rel, &driver_source(program));
        compile_with_javac(
            &javac,
            emitted.path(),
            &[driver],
            Some(emitted.path()),
            "compile driver against only the emitted class",
        );
        assert_eq!(
            run_with_java(&java, emitted.path(), &main, "verify emitted guard"),
            expected,
            "{}",
            java.display()
        );
    }
}

fn driver_class(program: &SingleGuard) -> (String, String) {
    match program.binary.rsplit_once('.') {
        Some((package, _)) => (
            format!("{}/Driver.java", package.replace('.', "/")),
            format!("{package}.Driver"),
        ),
        None => ("Driver.java".to_owned(), "Driver".to_owned()),
    }
}

fn replay_guard(dir: &Path, program: &SingleGuard, java: &Path) -> String {
    let (driver_rel, main) = driver_class(program);
    let driver = write_source(dir, &driver_rel, &driver_source(program));
    compile_debugless(
        dir,
        &[driver],
        Some(dir),
        "compile single-guard behavior driver",
    );
    run_with_java(java, dir, &main, "run single-guard behavior")
}

#[test]
fn single_string_guard_classes_keep_jvm_results_on_installed_jdks() {
    let homes = capable_jdk_homes();
    let mut widths = Vec::new();
    let mut bcis = Vec::new();
    for program in guard_shapes() {
        let (scratch, bytes, _) = compile_guard(program);
        let (_, sites) = locate_guard(program, &bytes);
        assert_eq!(sites.restart_value, 1);
        widths.push((sites.selector_width, sites.matched_width, sites.other_width));
        bcis.push(decoded_bcis(&bytes, program.method, program.descriptor));
        let expected = expected_guard_lines(program, &program.other.to_string());
        for home in &homes {
            assert_eq!(
                replay_guard(scratch.path(), program, &home.join("bin/java")),
                expected,
                "{} on {}",
                program.binary,
                home.display()
            );
        }
    }
    assert_ne!(
        bcis[0], bcis[1],
        "renamed wider variant must move decoded BCIs"
    );
    assert_ne!(
        widths[0], widths[1],
        "variant must change physical instruction widths"
    );
}

#[test]
fn single_string_guard_restart_two_keeps_fallback_and_jvm_exception() {
    let homes = capable_jdk_homes();
    for program in guard_shapes() {
        let (scratch, bytes, _) = compile_guard(program);
        let patched = patch_restart(program, &bytes);
        fs::write(scratch.path().join(program.class_file), &patched).unwrap();
        let expected = expected_guard_lines(program, "java.lang.IndexOutOfBoundsException");
        for home in &homes {
            assert_eq!(
                replay_guard(scratch.path(), program, &home.join("bin/java")),
                expected,
                "restart 2 on {}",
                home.display()
            );
        }
        let snapshot = open_snapshot(store_jar(&[(
            program.class_file.as_bytes(),
            patched.as_slice(),
        )]));
        let report = present(
            &snapshot,
            program.internal,
            program.method,
            program.descriptor,
            SourceTarget::JAVA_21,
        );
        assert_baseline_guard_fallback(&report, program.method, program.descriptor);
        let java17 = present(
            &snapshot,
            program.internal,
            program.method,
            program.descriptor,
            SourceTarget::JAVA_17,
        );
        assert_eq!(
            member(&java17, program.method, program.descriptor)
                .item
                .identity,
            member(&report, program.method, program.descriptor)
                .item
                .identity
        );
        assert_baseline_guard_fallback(&java17, program.method, program.descriptor);
    }
}

#[test]
fn single_string_guard_java17_keeps_identity_and_baseline_fallback() {
    for program in guard_shapes() {
        let (_scratch, _bytes, snapshot) = compile_guard(program);
        let java21 = present(
            &snapshot,
            program.internal,
            program.method,
            program.descriptor,
            SourceTarget::JAVA_21,
        );
        let java17 = present(
            &snapshot,
            program.internal,
            program.method,
            program.descriptor,
            SourceTarget::JAVA_17,
        );
        assert_eq!(
            member(&java17, program.method, program.descriptor)
                .item
                .identity,
            member(&java21, program.method, program.descriptor)
                .item
                .identity,
            "source target preserves physical method identity"
        );
        assert_baseline_guard_fallback(&java17, program.method, program.descriptor);
        assert_eq!(
            recovered(&java21, program.method, program.descriptor).quality,
            Quality::Structured
        );
    }
}

#[test]
fn public_engine_recovers_debugless_single_string_guard() {
    let (_scratch, bytes, snapshot) = compile_guard(&ONE_GUARD);
    let report = present(
        &snapshot,
        ONE_GUARD.internal,
        ONE_GUARD.method,
        ONE_GUARD.descriptor,
        SourceTarget::JAVA_21,
    );
    assert_recovered_guard(&ONE_GUARD, &bytes, &report);
}

#[test]
fn public_engine_recovers_renamed_wider_single_string_guard() {
    let (_scratch, bytes, snapshot) = compile_guard(&WIDE_GUARD);
    let report = present(
        &snapshot,
        WIDE_GUARD.internal,
        WIDE_GUARD.method,
        WIDE_GUARD.descriptor,
        SourceTarget::JAVA_21,
    );
    assert_recovered_guard(&WIDE_GUARD, &bytes, &report);
}

#[test]
fn generalized_guards_recover_and_shadowed_type_names_keep_their_refusal() {
    let descriptor = ONE_GUARD.descriptor;
    // Valid Java 21 guarded switches now recover cleanly and preserve exact JVM behavior.
    for (class, cases, accepts_null) in [
        ("Negated", "case String s when !s.isEmpty() -> 1;", false),
        ("OtherCall", "case String s when s.isBlank() -> 1;", false),
        (
            "TwoCalls",
            "case String s when s.isEmpty() || s.length() == 1 -> 1;",
            false,
        ),
        (
            "TwoGuards",
            "case String s when s.isEmpty() -> 1; case String s when s.isBlank() -> 2;",
            false,
        ),
        (
            "NullAndGuard",
            "case null -> 3; case String s when s.isEmpty() -> 1;",
            true,
        ),
    ] {
        let source = format!(
            "public class {class} {{ static int select(Object input) {{
                 return switch(input) {{ {cases} default -> 7; }}; }} }}"
        );
        let (orig_dir, _bytes, snapshot) = original("java21-general-guard", &source, class);
        let report = present(
            &snapshot,
            class,
            "select",
            descriptor,
            SourceTarget::JAVA_21,
        );
        let body = recovered(&report, "select", descriptor);
        assert_eq!(body.quality, Quality::Structured, "{class}: {}", body.text);
        let driver = format!(
            r#"public final class Driver {{
                public static void main(String[] args) {{
                    for (Object o : new Object[]{{"", " ", "x", "ab", 5}})
                        System.out.println({class}.select(o));
                    if ({accepts_null}) {{
                        System.out.println({class}.select(null));
                    }} else {{
                        try {{ {class}.select(null); throw new AssertionError("null"); }}
                        catch (NullPointerException e) {{ System.out.println("NPE"); }}
                    }}
                }}
            }}"#
        );
        let replay = |dir: &Path| {
            let main = write_source(dir, "Driver.java", &driver);
            compile_with_classpath(dir, &[main], Some(dir), "compile general guard driver");
            java(dir, "Driver", &[], "verify general guard behavior")
        };
        let expected = replay(orig_dir.path());
        let emitted = ScratchDir::new(&format!("java21-general-{class}"));
        compile_emitted(&report, emitted.path(), class);
        assert_eq!(replay(emitted.path()), expected, "{class}");
    }
    // Shadowed package prefixes and type parameters MUST remain strictly refused.
    for (class, class_params, method_params, cases) in [
        ("java", "", "", "case String s when s.isEmpty() -> 1;"),
        (
            "ClassShadow",
            "<java>",
            "",
            "case String s when s.isEmpty() -> 1;",
        ),
        (
            "MethodShadow",
            "",
            "<java>",
            "case String s when s.isEmpty() -> 1;",
        ),
    ] {
        let source = format!(
            "public class {class}{class_params} {{ static {method_params} int select(Object input) {{
                 return switch(input) {{ {cases} default -> 7; }}; }} }}"
        );
        let (_dir, _bytes, snapshot) = original("java21-unproved-guard", &source, class);
        assert_unproved_guard(&snapshot, class, descriptor);
    }
}

fn assert_unproved_guard(snapshot: &ArtifactSnapshot, class: &str, descriptor: &str) {
    let report = present(snapshot, class, "select", descriptor, SourceTarget::JAVA_21);
    let body = recovered(&report, "select", descriptor);
    assert_ne!(body.quality, Quality::Structured, "{class}: {}", body.text);
    assert!(
        !common::non_comment_text(&body.text).contains(" when "),
        "{class}: {}",
        body.text
    );
    assert!(
        !body.fallbacks.is_empty(),
        "{class}: {:?}",
        body.diagnostics
    );
    assert!(
        body.proof_obligations
            .iter()
            .all(|record| record.rule.rule() != "switch"
                || record.outcome != ProofObligationOutcome::Proved),
        "{class}: {:?}",
        body.proof_obligations
    );
}

#[test]
fn inherited_and_enclosing_member_types_can_shadow_the_guard_label() {
    let dir = ScratchDir::new("java21-guard-member-shadow");
    let guard = "static int select(Object input) { return switch(input) {
            case String s when s.isEmpty() -> 9; default -> 4; }; }";
    let source = format!(
        "class Parent {{ static class java {{}} }}
            interface WithType {{ class java {{}} }}
            class Child extends Parent {{ {guard} }}
            class Implementor implements WithType {{ {guard} }}
            class Enclosing {{ static class java {{}} static class Nested {{ {guard} }} }}"
    );
    let file = write_source(dir.path(), "Scopes.java", &source);
    compile(
        dir.path(),
        &[file],
        "compile guarded declarations with shadowing member types",
    );
    let classes = [
        "Parent",
        "Parent$java",
        "WithType",
        "WithType$java",
        "Child",
        "Implementor",
        "Enclosing",
        "Enclosing$java",
        "Enclosing$Nested",
    ]
    .map(|class| {
        let entry = format!("{class}.class");
        let bytes = fs::read(dir.path().join(&entry)).unwrap();
        (entry, bytes)
    });
    let entries: Vec<_> = classes
        .iter()
        .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
        .collect();
    let snapshot = open_snapshot(store_jar(&entries));
    for class in ["Child", "Implementor", "Enclosing$Nested"] {
        assert_unproved_guard(&snapshot, class, ONE_GUARD.descriptor);
    }
}

#[test]
fn swapped_guard_dispatch_targets_preserve_the_existing_fallback() {
    // Swap only the two offsets of the singleton lookupswitch. The class still verifies,
    // but the case key now returns the default integer, and a non-String enters checkcast.
    let program = &ONE_GUARD;
    let (scratch, mut bytes, _) = compile_guard(program);
    let (code, sites) = locate_guard(program, &bytes);
    let dispatch = code
        .instructions
        .iter()
        .find(|ins| ins.bci == sites.dispatch_bci)
        .unwrap();
    let end = usize::try_from(dispatch.span.start + dispatch.span.length).unwrap();
    let (table, after) = bytes[..end].split_at_mut(end - 4);
    table[end - 16..end - 12].swap_with_slice(after);
    fs::write(scratch.path().join(program.class_file), &bytes).unwrap();
    for home in capable_jdk_homes() {
        assert_eq!(
            replay_guard(scratch.path(), program, &home.join("bin/java")),
            format!(
                "empty={0}\nnonempty={0}\nnonstring=java.lang.ClassCastException\nnull=java.lang.NullPointerException\n",
                program.other
            )
        );
    }
    let snapshot = open_snapshot(store_jar(&[(program.class_file.as_bytes(), &bytes)]));
    assert_unproved_guard(&snapshot, program.internal, program.descriptor);
}

#[test]
fn standalone_guard_replays_its_binding_and_stops_atomically() {
    let program = &ONE_GUARD;
    let (_, bytes, snapshot) = compile_guard(program);
    let class = present(
        &snapshot,
        program.internal,
        program.method,
        program.descriptor,
        SourceTarget::JAVA_21,
    );
    let method = member(&class, program.method, program.descriptor);
    let mut environment =
        class_source_request(&snapshot, program.internal, EnvironmentPolicy::PlainJar).environment;
    environment.profile.java_release = 21;
    let request = MethodOperationRequest {
        method: MethodRef::Method {
            method: method.item.identity.clone(),
        },
        environment,
    };
    let run = |evidence: &RecoveryEvidenceRequest, budget: &mut Budget| {
        Engine::new()
            .recover_target_with_evidence(
                slice::from_ref(&snapshot),
                SourceTarget::JAVA_21,
                &request,
                evidence,
                budget,
            )
            .expect("valid standalone method request")
    };
    let essential = RecoveryEvidenceRequest::essential();
    let OperationOutcome::Performed(full) = run(&essential, &mut task_budget(&[]).unwrap()) else {
        panic!("standalone guard recovery completes");
    };
    let body = full.recovered.recovery();
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    let class_body = recovered(&class, program.method, program.descriptor);
    assert_eq!(body.text, class_body.text);
    let binding = body
        .artifact
        .binding()
        .expect("the read-owning Engine publishes a binding");
    let (_, sites) = locate_guard(program, &bytes);
    let evidence = RecoveryEvidenceRequest::all()
        .with_driver_bci_range(BytecodeRange::new(sites.restart_bci, sites.restart_bci + 1))
        .with_expected_artifact(binding.clone());
    let OperationOutcome::Performed(replay) = run(&evidence, &mut task_budget(&[]).unwrap()) else {
        panic!("bound replay completes");
    };
    let replay = replay.recovered.recovery();
    assert_eq!(replay.artifact.agreement(), &ArtifactAgreement::Agreed);
    assert_eq!(replay.text, body.text);
    assert_eq!(replay.regions, class_body.regions);
    assert!(
        replay
            .proof_obligations
            .iter()
            .any(|proof| proof.rule.rule() == "switch"
                && proof.bci == Some(sites.dispatch_bci)
                && proof.positions.contains(&sites.restart_bci))
    );

    let mut previous = serde_json::to_value(binding).unwrap();
    assert_eq!(binding.engine().contract, RECOVERY_SEMANTICS);
    previous["engine"]["contract"] = serde_json::json!(RECOVERY_SEMANTICS - 1);
    let expected = serde_json::from_value(previous).unwrap();
    let evidence = RecoveryEvidenceRequest::all().with_expected_artifact(expected);
    let OperationOutcome::Performed(stale) = run(&evidence, &mut task_budget(&[]).unwrap()) else {
        panic!("the same method can be recovered under the current contract");
    };
    let stale = stale.recovered.recovery();
    let ArtifactAgreement::Mismatched { mismatch } = stale.artifact.agreement() else {
        panic!("a different recovery contract cannot receive this guard's evidence");
    };
    assert_eq!(mismatch.dimensions(), [ArtifactDimension::Configuration]);
    assert_eq!(stale.artifact.binding(), Some(binding));
    assert_eq!(stale.text, body.text);
    assert_eq!(
        stale.evidence.state(RecoveryEvidenceKind::ProofObligations),
        EvidenceState::NotPerformed
    );
    assert!(stale.proof_obligations.is_empty());

    let mut limits = full.limits.clone();
    limits.output_bytes = full.usage.output_bytes.checked_sub(1).unwrap();
    let OperationOutcome::Performed(stopped) = run(&essential, &mut Budget::new(limits)) else {
        panic!("the output stop reaches the selected physical method");
    };
    let stopped = stopped.recovered.recovery();
    assert!(
        matches!(
            stopped.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes
                },
                ..
            }
        ),
        "{:?}",
        stopped.execution
    );
    assert_eq!(stopped.content, RecoveryContent::NotProduced);
    assert!(
        stopped.text.is_empty()
            && stopped.source_map.is_empty()
            && stopped.artifact.binding().is_none()
    );

    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcome = run(
        &essential,
        &mut Budget::with_cancellation_token(full.limits, cancel),
    );
    match outcome {
        OperationOutcome::Incomplete(candidates) => assert!(matches!(
            candidates.execution,
            ExecutionReport::Cancelled { .. }
        )),
        OperationOutcome::Performed(stopped) => {
            let stopped = stopped.recovered.recovery();
            assert!(matches!(
                stopped.execution,
                ExecutionReport::Cancelled { .. }
            ));
            assert_eq!(stopped.content, RecoveryContent::NotProduced);
            assert!(stopped.text.is_empty() && stopped.artifact.binding().is_none());
        }
        OperationOutcome::Ambiguous(_) => panic!("the physical method identity is unique"),
    }
}
