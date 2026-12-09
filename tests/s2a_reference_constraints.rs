//! Public-entry regression for complete write/use constraints, independent of debug metadata.
mod common;

use jarde::*;

#[test]
fn reference_declarations_reconcile_all_producers_copies_and_uses() {
    for bytes in [
        include_bytes!("fixtures/s2a-reference-constraints/jars/corretto8-debug.jar").as_slice(),
        include_bytes!("fixtures/s2a-reference-constraints/jars/corretto8-no-debug.jar"),
        include_bytes!("fixtures/s2a-reference-constraints/jars/openjdk23-debug.jar"),
        include_bytes!("fixtures/s2a-reference-constraints/jars/openjdk23-no-debug.jar"),
    ] {
        let report = source(bytes, "ReferenceCases", EnvironmentPolicy::PlainJar);
        for (name, declaration) in [
            ("interfaceCall", "ReferenceCases$Answer "),
            ("nullCopyChain", "java.lang.String "),
            ("covariantArrayRead", "java.lang.CharSequence[] "),
            ("objectExchange", "java.lang.Object "),
            ("explicitCast", "java.lang.Object "),
        ] {
            let method = report
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == name.as_bytes())
                .unwrap();
            let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
                panic!("{name} has no body");
            };
            assert_eq!(
                body.quality,
                jarde_jvm::ir::Quality::Structured,
                "{name}: {}",
                body.text
            );
            assert!(method.markers.is_empty(), "{name}: {:?}", method.markers);
            assert!(body.text.contains(declaration), "{name}: {}", body.text);
            if name == "nullCopyChain" {
                assert!(!body.text.contains("java.lang.Object "), "{}", body.text);
            }
            if name == "explicitCast" {
                assert!(body.text.contains("(java.lang.String) "), "{}", body.text);
            }
        }
    }
}

#[test]
fn null_and_differing_reference_phis_recover_as_typed_declarations() {
    for bytes in [
        include_bytes!("fixtures/s2a-reference-constraints/null-phi/jars/corretto8-debug.jar")
            .as_slice(),
        include_bytes!("fixtures/s2a-reference-constraints/null-phi/jars/corretto8-no-debug.jar"),
        include_bytes!("fixtures/s2a-reference-constraints/null-phi/jars/openjdk23-debug.jar"),
        include_bytes!("fixtures/s2a-reference-constraints/null-phi/jars/openjdk23-no-debug.jar"),
    ] {
        let report = source(bytes, "NullPhiChoices", EnvironmentPolicy::PlainJar);
        for (name, declaration, expression) in [
            ("bothNull", "java.lang.Object ", "? null : null;"),
            (
                "differingReferences",
                "java.lang.CharSequence ",
                "? \"left\" : new java.lang.StringBuilder(\"right\");",
            ),
        ] {
            let method = report
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == name.as_bytes())
                .unwrap();
            let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
                panic!("{name} has no body");
            };
            assert_eq!(
                body.quality,
                jarde_jvm::ir::Quality::Structured,
                "{name}: {}",
                body.text
            );
            assert!(method.markers.is_empty(), "{name}: {:?}", method.markers);
            assert!(body.text.contains(declaration), "{name}: {}", body.text);
            assert!(body.text.contains(expression), "{name}: {}", body.text);
        }
    }
}

#[test]
fn lambda_captures_preserve_the_original_overload_targets() {
    for bytes in [
        include_bytes!(
            "fixtures/s2a-reference-constraints/capture-upcasts/jars/corretto8-debug.jar"
        )
        .as_slice(),
        include_bytes!(
            "fixtures/s2a-reference-constraints/capture-upcasts/jars/corretto8-no-debug.jar"
        ),
        include_bytes!(
            "fixtures/s2a-reference-constraints/capture-upcasts/jars/openjdk23-debug.jar"
        ),
        include_bytes!(
            "fixtures/s2a-reference-constraints/capture-upcasts/jars/openjdk23-no-debug.jar"
        ),
    ] {
        let report = source(bytes, "CaptureUpcasts", EnvironmentPolicy::PlainJar);
        for (
            name,
            declaration,
            site_call,
            expanded_call,
            helper,
            helper_descriptor,
            implementation_call,
        ) in [
            (
                "one",
                "java.lang.Integer ",
                "lambda$one$0((java.lang.Number) ",
                "pick((java.lang.Number) ",
                "lambda$one$0",
                b"(Ljava/lang/Number;)Ljava/lang/String;".as_slice(),
                "pick(",
            ),
            (
                "two",
                "java.lang.String ",
                "lambda$two$1((java.lang.Object) ",
                "kind((java.lang.Object) ",
                "lambda$two$1",
                b"(Ljava/lang/Object;)Ljava/lang/String;".as_slice(),
                "kind(",
            ),
        ] {
            let method = report
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == name.as_bytes())
                .unwrap();
            let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
                panic!("{name} has no body");
            };
            assert_eq!(
                body.quality,
                jarde_jvm::ir::Quality::Structured,
                "{name}: {}",
                body.text
            );
            assert!(method.markers.is_empty(), "{name}: {:?}", method.markers);
            assert!(body.text.contains(declaration), "{name}: {}", body.text);
            assert!(body.text.contains(site_call), "{name}: {}", body.text);
            assert!(
                report.text.contains(expanded_call),
                "{name}: {}",
                report.text
            );

            let implementation = report
                .methods
                .iter()
                .find(|candidate| {
                    candidate.item.name.raw().0 == helper.as_bytes()
                        && candidate.item.descriptor.raw().0 == helper_descriptor
                })
                .unwrap();
            let ClassSourceOutcome::Recovered {
                report: implementation_body,
                ..
            } = &implementation.outcome
            else {
                panic!("{helper} has no body");
            };
            assert_eq!(
                implementation_body.quality,
                jarde_jvm::ir::Quality::Structured,
                "{helper}: {}",
                implementation_body.text
            );
            assert!(
                implementation.markers.is_empty(),
                "{helper}: {:?}",
                implementation.markers
            );
            assert!(
                implementation_body.text.contains(implementation_call),
                "{helper}: {}",
                implementation_body.text
            );
        }
    }
}

fn source(bytes: &[u8], class: &str, policy: EnvironmentPolicy) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".into()),
        },
    };
    let OperationOutcome::Performed(report) = engine
        .class_source(std::slice::from_ref(&snapshot), &request, &mut budget)
        .unwrap()
    else {
        panic!("one physical root is selected");
    };
    report
}

#[test]
fn refined_locals_keep_original_reference_checks_legal() {
    let report = source(
        include_bytes!(
            "fixtures/s2a-reference-constraints/checked-reference/CheckedReference.class"
        ),
        "CheckedReference",
        EnvironmentPolicy::SingleClass,
    );
    for name in ["cast", "test"] {
        let method = report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == name.as_bytes())
            .unwrap();
        let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
            panic!("{name}");
        };
        assert_eq!(
            body.quality,
            jarde_jvm::ir::Quality::Structured,
            "{}",
            body.text
        );
        assert!(method.markers.is_empty(), "{:?}", method.markers);
        assert!(
            body.text.contains("java.lang.String local0"),
            "{}",
            body.text
        );
        assert!(
            body.text.contains("(java.lang.Object) local0"),
            "{}",
            body.text
        );
        assert!(body.text.contains("java.lang.Integer"), "{}", body.text);
    }
}

#[test]
fn captures_use_final_declarations_and_mutually_exclusive_writes() {
    let report = source(
        include_bytes!(
            "fixtures/s2a-reference-constraints/capture-use-boundary-v1/CapturedType.class"
        ),
        "CapturedType",
        EnvironmentPolicy::SingleClass,
    );
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .unwrap();
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("run");
    };
    assert_eq!(
        body.quality,
        jarde_jvm::ir::Quality::Structured,
        "{}",
        body.text
    );
    assert!(method.markers.is_empty(), "{:?}", method.markers);
    assert!(
        body.text.contains("java.lang.Number local1"),
        "{}",
        body.text
    );
    assert!(
        body.text.contains("local1 = java.lang.Integer.valueOf(3);"),
        "{}",
        body.text
    );
    assert!(
        body.text
            .contains("local1 = java.lang.Double.valueOf(0x1.0000000000000p2d);"),
        "{}",
        body.text
    );
    assert!(
        report
            .text
            .contains("() -> CapturedType.lambda$run$0$jarde(local1)"),
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("lambda$run$0$jarde(java.lang.Number arg0)"),
        "{}",
        report.text
    );
    let companion = report
        .methods
        .iter()
        .find(|candidate| {
            candidate.item.name.raw().0 == b"lambda$run$0"
                && candidate.item.descriptor.raw().0 == b"(Ljava/lang/Number;)Ljava/lang/String;"
        })
        .unwrap();
    let declaration = companion.declaration.as_deref().unwrap();
    assert!(
        declaration.contains("lambda$run$0(java.lang.Number arg0)"),
        "{declaration}"
    );
    let ClassSourceOutcome::Recovered {
        report: companion_body,
        ..
    } = &companion.outcome
    else {
        panic!("lambda$run$0");
    };
    assert!(
        companion_body.text.contains("pick(arg0)"),
        "{}",
        companion_body.text
    );
}

fn compile_java17_class(
    scratch: &common::ScratchDir,
    subdir: &str,
    class_name: &str,
    source: &str,
    debug_info: bool,
) -> (Vec<u8>, std::path::PathBuf) {
    let src_dir = scratch.path().join(format!("{subdir}/src"));
    let cls_dir = scratch.path().join(format!("{subdir}/classes"));
    std::fs::create_dir_all(&src_dir).expect("create src dir");
    std::fs::create_dir_all(&cls_dir).expect("create classes dir");
    let src_path = src_dir.join(format!("{class_name}.java"));
    std::fs::write(&src_path, source).expect("write java source");
    let mut cmd = std::process::Command::new(common::java_tool("javac"));
    cmd.args(["--release", "17"]);
    if debug_info {
        cmd.arg("-g");
    } else {
        cmd.arg("-g:none");
    }
    let output = cmd
        .arg("-d")
        .arg(&cls_dir)
        .arg(&src_path)
        .output()
        .expect("javac --release 17 starts");
    assert!(
        output.status.success(),
        "javac --release 17 failed for {class_name}:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let class_bytes =
        std::fs::read(cls_dir.join(format!("{class_name}.class"))).expect("read class file");
    let jar_bytes = common::store_jar(&[(format!("{class_name}.class").as_bytes(), &class_bytes)]);
    (jar_bytes, cls_dir)
}

fn run_java17(classpath: &std::path::Path, main_class: &str) -> String {
    let output = std::process::Command::new(common::java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg(main_class)
        .output()
        .expect("java -Xverify:all starts");
    assert!(
        output.status.success(),
        "java -Xverify:all failed for {main_class}:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn recover_java17_class(
    jar_bytes: Vec<u8>,
    class_name: &str,
) -> (ClassSourceReport, UsageSnapshot, std::time::Duration) {
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("open budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(jar_bytes), &mut open_budget)
        .expect("open jar");
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_17,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 23,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let mut recover_budget = task_budget(&[]).expect("recover budget");
    let start = std::time::Instant::now();
    let OperationOutcome::Performed(report) = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &request,
            &mut recover_budget,
        )
        .expect("class_source succeeds")
    else {
        panic!("expected Performed outcome for {class_name}");
    };
    (report, recover_budget.usage(), start.elapsed())
}

#[test]
fn slot_reuse_array_and_element_loop_recovers_bounded_and_executes_identically() {
    // Structured `while` loop reusing one local slot for `String[]` (`slot --(1)--> value`)
    // in one branch and `String` (`slot --(0)--> value`) in another branch.
    const APPEND_HEADERS_ISOMORPH: &str = r#"import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.Map;

public class HeaderSlotReuse {
    @SuppressWarnings("rawtypes")
    public static String appendHeaders(Map params) {
        StringBuilder out = new StringBuilder();
        Iterator iter = params.entrySet().iterator();
        while (iter.hasNext()) {
            Map.Entry entry = (Map.Entry) iter.next();
            String name = (String) entry.getKey();
            Object value = entry.getValue();
            if (value instanceof String[]) {
                String[] array = (String[]) value;
                value = array[0];
            }
            if (value instanceof String) {
                String text = value.toString().trim();
                value = text;
            }
            if (value != null && !value.toString().isEmpty()) {
                out.append(name).append('=').append(value).append(';');
            }
        }
        return out.toString();
    }

    public static void main(String[] args) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("single", new String[] { "  hello  " });
        m.put("blank", "   ");
        m.put("trimmed", " 42 ");
        m.put("num", Integer.valueOf(7));
        System.out.println(appendHeaders(m));
    }
}
"#;

    // No-debug (`-g:none`) variant: reuses the exact same local slot for `String[]`
    // (`slot --(1)--> value`) and `String` (`slot --(0)--> value`) without any LVT metadata.
    const NODEBUG_SLOT_REUSE: &str = r#"public class NoDebugSlotReuse {
    public static String normalizeValue(Object value) {
        if (value instanceof String[]) {
            String[] array = (String[]) value;
            value = array[0];
        }
        if (value instanceof String) {
            String text = value.toString().trim();
            value = text;
        }
        return value == null ? "<null>" : value.toString();
    }

    public static void main(String[] args) {
        System.out.println(
            normalizeValue(new String[] { "  hello  " })
                + "|"
                + normalizeValue(" 42 ")
                + "|"
                + normalizeValue(Integer.valueOf(7))
                + "|"
                + normalizeValue(null)
        );
    }
}
"#;

    // Metamorphic variant: renamed class/method/locals, altered literal values, and shifted BCIs
    // via a prelude before the slot-reuse `while` loop.
    const METAMORPHIC_ISOMORPH: &str = r#"import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.Map;

public class MetaPayloadNormalizer {
    @SuppressWarnings("rawtypes")
    public static String normalizeEntries(String prefix, Map entries) {
        StringBuilder acc = new StringBuilder();
        if (prefix != null && !prefix.isEmpty()) {
            acc.append(prefix).append('|');
        }
        Iterator cursor = entries.entrySet().iterator();
        while (cursor.hasNext()) {
            Map.Entry pair = (Map.Entry) cursor.next();
            String key = (String) pair.getKey();
            Object payload = pair.getValue();
            if (payload instanceof String[]) {
                String[] items = (String[]) payload;
                payload = items[0];
            }
            if (payload instanceof String) {
                String trimmed = payload.toString().trim();
                payload = trimmed;
            }
            if (payload != null && !payload.toString().isEmpty()) {
                acc.append(key).append(':').append(payload).append(',');
            }
        }
        return acc.toString();
    }

    public static void main(String[] args) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("one", new String[] { "  world  " });
        m.put("empty", "  ");
        m.put("raw", " 99 ");
        m.put("count", Integer.valueOf(13));
        System.out.println(normalizeEntries("v2", m));
    }
}
"#;

    // Multi-block slot-reuse shape mirroring ActiveMQ `SendMessage#appendHeaders` (cross-block
    // `array.length == 1` + `text.length() == 0` inside a `while` loop): must never explode.
    const CROSS_BLOCK_SLOT_REUSE: &str = r#"import java.util.Iterator;
import java.util.Map;

public class CrossBlockSlotReuse {
    public static String appendHeaders(Map<String, Object> params) {
        StringBuilder out = new StringBuilder();
        Iterator<Map.Entry<String, Object>> iter = params.entrySet().iterator();
        while (iter.hasNext()) {
            Map.Entry<String, Object> entry = iter.next();
            String name = entry.getKey();
            Object value = entry.getValue();
            if (value instanceof String[]) {
                String[] array = (String[]) value;
                if (array.length == 1) {
                    value = array[0];
                } else {
                    value = null;
                }
            }
            if (value instanceof String) {
                String text = value.toString().trim();
                if (text.length() == 0) {
                    value = null;
                } else {
                    value = text;
                }
            }
            if (value != null) {
                out.append(name).append('=').append(value).append(';');
            }
        }
        return out.toString();
    }
}
"#;

    let scratch = common::ScratchDir::new("m1-slot-reuse");
    for (variant, class_name, method_name, java_src, debug_info) in [
        (
            "loop-debug",
            "HeaderSlotReuse",
            "appendHeaders",
            APPEND_HEADERS_ISOMORPH,
            true,
        ),
        (
            "meta-loop-debug",
            "MetaPayloadNormalizer",
            "normalizeEntries",
            METAMORPHIC_ISOMORPH,
            true,
        ),
        (
            "nodebug",
            "NoDebugSlotReuse",
            "normalizeValue",
            NODEBUG_SLOT_REUSE,
            false,
        ),
    ] {
        let (jar_bytes, orig_cp) =
            compile_java17_class(&scratch, variant, class_name, java_src, debug_info);
        let orig_stdout = run_java17(&orig_cp, class_name);

        let (report, usage, elapsed) = recover_java17_class(jar_bytes, class_name);
        let method = report
            .methods
            .iter()
            .find(|m| m.item.name.raw().0 == method_name.as_bytes())
            .expect("target method present");
        let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
            panic!("{variant}/{method_name} did not recover");
        };
        assert_eq!(
            body.quality,
            jarde_jvm::ir::Quality::Structured,
            "{variant}/{method_name} must be Structured:\n{}",
            body.text
        );
        assert!(
            method.markers.is_empty(),
            "{variant}/{method_name} markers: {:?}",
            method.markers
        );
        assert!(
            usage.ir_items < 20_000,
            "{variant}/{method_name} ir_items exploded: {} (elapsed {:?})",
            usage.ir_items,
            elapsed
        );
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "{variant}/{method_name} took too long: {:?}",
            elapsed
        );

        let (_, rec_cp) = compile_java17_class(
            &scratch,
            &format!("{variant}-recovered"),
            class_name,
            &report.text,
            true,
        );
        let rec_stdout = run_java17(&rec_cp, class_name);
        assert_eq!(
            rec_stdout, orig_stdout,
            "{variant}/{class_name} behavior diverged!\nRecovered:\n{}",
            report.text
        );
    }

    // Even on the cross-block slot-reuse shape (mirroring SendMessage#appendHeaders), recovery
    // must remain strictly bounded (never exploding ir_items to millions).
    let (cross_jar, _) = compile_java17_class(
        &scratch,
        "cross-block",
        "CrossBlockSlotReuse",
        CROSS_BLOCK_SLOT_REUSE,
        false,
    );
    let (_report, cross_usage, cross_elapsed) =
        recover_java17_class(cross_jar, "CrossBlockSlotReuse");
    assert!(
        cross_usage.ir_items < 20_000,
        "cross-block ir_items exploded: {} (elapsed {:?})",
        cross_usage.ir_items,
        cross_elapsed
    );
}

#[test]
fn consistent_fan_out_null_array_recovers_typed_and_executes_identically() {
    const FAN_OUT_SOURCE: &str = r#"public class FanOutNullArray {
    static String lastSeen = "";

    static void useString(String s) {
        lastSeen = String.valueOf(s);
    }

    public static int fanOut(boolean trigger) {
        String[] a = null;
        String[] b = a;
        if (trigger) {
            String c = a[0];
            useString(c);
            return b.length;
        }
        return b == null ? 17 : b.length;
    }

    public static void main(String[] args) {
        int safe = fanOut(false);
        String npe = "none";
        try {
            fanOut(true);
        } catch (NullPointerException ex) {
            npe = "npe";
        }
        System.out.println(safe + ":" + npe + ":" + lastSeen);
    }
}
"#;

    let scratch = common::ScratchDir::new("m1-fan-out");
    let (jar_bytes, orig_cp) =
        compile_java17_class(&scratch, "orig", "FanOutNullArray", FAN_OUT_SOURCE, false);
    let orig_stdout = run_java17(&orig_cp, "FanOutNullArray");
    assert_eq!(orig_stdout.trim(), "17:npe:");

    let (report, _usage, _elapsed) = recover_java17_class(jar_bytes, "FanOutNullArray");
    let method = report
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"fanOut")
        .expect("fanOut present");
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("fanOut did not recover");
    };
    assert_eq!(
        body.quality,
        jarde_jvm::ir::Quality::Structured,
        "fanOut must be Structured:\n{}",
        body.text
    );
    assert!(method.markers.is_empty(), "markers: {:?}", method.markers);
    assert!(
        body.text.contains("java.lang.String[] "),
        "fanOut must preserve String[] type on fan-out copy:\n{}",
        body.text
    );

    let (_, rec_cp) = compile_java17_class(&scratch, "rec", "FanOutNullArray", &report.text, true);
    let rec_stdout = run_java17(&rec_cp, "FanOutNullArray");
    assert_eq!(
        rec_stdout, orig_stdout,
        "FanOutNullArray behavior diverged!\nRecovered:\n{}",
        report.text
    );
}
