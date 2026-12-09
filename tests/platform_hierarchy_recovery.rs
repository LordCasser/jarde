//! End-to-end `Engine::class_source` (`EnvironmentPolicy::PlainJar`) recovery, controlled
//! `javac --release 8` recompilation, `java -Xverify:all` execution equivalence, metamorphic
//! invariants, release isolation, and adversarial counterexamples for the verified core JDK
//! direct-parent tables (`JAVA8_DIRECT_PARENTS` / `JAVA23_DIRECT_PARENTS`).

mod common;

use common::{ScratchDir, compile_java8, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const CORE_PLATFORM_HIERARCHY_SOURCE: &str = r#"package probe;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.Reader;
import java.io.StringReader;
import java.io.StringWriter;
import java.io.Writer;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;

public class PlatformHierarchyProbe {
    static String readAll(Reader reader) throws IOException {
        StringBuilder sb = new StringBuilder();
        int ch;
        while ((ch = reader.read()) != -1) {
            sb.append((char) ch);
        }
        return sb.toString();
    }

    static String parseStringLikeGson(String payload) throws IOException {
        return readAll(new StringReader(payload));
    }

    static void writePayload(Writer writer, String payload) throws IOException {
        writer.write(payload);
        writer.flush();
    }

    static String formatViaStringWriter(String payload) throws IOException {
        StringWriter sw = new StringWriter();
        writePayload(sw, payload);
        return sw.toString();
    }

    static int sumStream(InputStream in) throws IOException {
        int total = 0;
        int b;
        while ((b = in.read()) != -1) {
            total += b;
        }
        return total;
    }

    static int sumBytes(byte[] data) throws IOException {
        return sumStream(new ByteArrayInputStream(data));
    }

    static void writeBytes(OutputStream out, byte[] data) throws IOException {
        out.write(data);
    }

    static int copyViaByteArrayOutput(byte[] data) throws IOException {
        ByteArrayOutputStream baos = new ByteArrayOutputStream();
        writeBytes(baos, data);
        return baos.size();
    }

    static int listLen(List<String> items) {
        return items.size();
    }

    static int collectionLen(Collection<String> items) {
        return items.size();
    }

    static int mapLen(Map<String, Integer> map) {
        return map.size();
    }

    static <T extends Comparable<T>> T maxComparable(T a, T b) {
        return a.compareTo(b) >= 0 ? a : b;
    }

    static <T extends Number> double sumNumber(T a, T b) {
        return a.doubleValue() + b.doubleValue();
    }

    static String exerciseCollectionsAndCore() {
        ArrayList<String> list = new ArrayList<String>();
        list.add("alpha");
        list.add("beta");
        ConcurrentHashMap<String, Integer> map = new ConcurrentHashMap<String, Integer>();
        map.put("k", 7);
        BigInteger bigger = maxComparable(new BigInteger("12"), new BigInteger("34"));
        double total = sumNumber(new AtomicInteger(5), new AtomicInteger(9));
        return listLen(list) + ":" + collectionLen(list) + ":" + mapLen(map) + ":" + bigger + ":" + (int) total;
    }

    public static void main(String[] args) throws IOException {
        String text = parseStringLikeGson("hello-reader");
        String written = formatViaStringWriter("hello-writer");
        byte[] bytes = "ABC".getBytes(StandardCharsets.UTF_8);
        int sum = sumBytes(bytes);
        int outLen = copyViaByteArrayOutput(bytes);
        String extra = exerciseCollectionsAndCore();
        System.out.println(text + "|" + written + "|" + sum + "|" + outLen + "|" + extra);
    }
}
"#;

fn strip_comment_lines(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        if !line.trim_start().starts_with("//") {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn compile_java_release(dir: &Path, release: &str, sources: &[(&str, &str)]) {
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write java source");
        paths.push(path);
    }
    let output = Command::new(java_tool("javac"))
        .args(["--release", release, "-Xlint:-options", "-g:none", "-d"])
        .arg(dir)
        .args(&paths)
        .output()
        .expect("javac starts");
    assert!(
        output.status.success(),
        "javac --release {release} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_java(classpath: &Path, main_class: &str) -> String {
    let output = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg(main_class)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "java -Xverify:all {main_class} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn recover_plain_jar(
    snapshot: &ArtifactSnapshot,
    internal_name: &str,
    java_release: u16,
    source_target: SourceTarget,
) -> ClassSourceReport {
    let request = ClassSourceRequest {
        source_target,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(internal_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let mut budget = task_budget(&[]).expect("default task budget");
    match Engine::new()
        .class_source(slice::from_ref(snapshot), &request, &mut budget)
        .expect("class_source succeeds")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("expected Performed for `{internal_name}`, got {other:?}"),
    }
}

fn assert_all_methods_structured(report: &ClassSourceReport, label: &str) {
    assert!(
        !report.text.contains("@bytecode"),
        "{label}: unexpected @bytecode fallback:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("not recovered:"),
        "{label}: unexpected method refusal:\n{}",
        report.text
    );
    assert!(
        !report
            .text
            .contains("no safe reference conversion evidence"),
        "{label}: unexpected reference conversion refusal:\n{}",
        report.text
    );
    for method in &report.methods {
        for marker in &method.markers {
            assert!(
                marker.contains("generic Signature projection refused"),
                "{label}: method `{}` had unexpected marker `{marker}`",
                String::from_utf8_lossy(&method.item.name.raw().0),
            );
        }
        match &method.outcome {
            ClassSourceOutcome::Recovered {
                report: method_report,
                ..
            } => {
                assert_eq!(
                    method_report.quality,
                    jarde_jvm::ir::Quality::Structured,
                    "{label}: method `{}` quality mismatch:\n{}",
                    String::from_utf8_lossy(&method.item.name.raw().0),
                    method_report.text
                );
            }
            other => panic!(
                "{label}: method `{}` not recovered: {other:?}",
                String::from_utf8_lossy(&method.item.name.raw().0)
            ),
        }
    }
}

fn compile_recover_recompile_and_compare(
    label: &str,
    pkg_dir: &str,
    simple_name: &str,
    source: &str,
    expected_stdout: &str,
) {
    let scratch = ScratchDir::new(label);
    let orig_dir = scratch.path().join("orig");
    fs::create_dir_all(&orig_dir).unwrap();
    let rel_java = format!("{pkg_dir}/{simple_name}.java");
    let rel_class = format!("{pkg_dir}/{simple_name}.class");
    let internal_name = format!("{pkg_dir}/{simple_name}");
    let binary_name = format!("{}.{simple_name}", pkg_dir.replace('/', "."));

    compile_java8(&orig_dir, &[(&rel_java, source)], false);
    let class_bytes = fs::read(orig_dir.join(&rel_class)).expect("compiled class exists");
    let original_stdout = run_java(&orig_dir, &binary_name);
    assert_eq!(
        original_stdout, expected_stdout,
        "{label}: original stdout mismatch"
    );

    let jar = store_jar(&[(rel_class.as_bytes(), &class_bytes)]);
    let snapshot = open_snapshot(jar);

    for release in [8_u16, 23] {
        let report = recover_plain_jar(&snapshot, &internal_name, release, SourceTarget::JAVA_8);
        assert_all_methods_structured(&report, &format!("{label} (release {release})"));

        let recompile_dir = scratch.path().join(format!("recompiled-r{release}"));
        fs::create_dir_all(&recompile_dir).unwrap();
        let stripped = strip_comment_lines(&report.text);
        compile_java_release(&recompile_dir, "8", &[(&rel_java, &stripped)]);
        let recompiled_stdout = run_java(&recompile_dir, &binary_name);
        assert_eq!(
            recompiled_stdout, original_stdout,
            "{label} (release {release}): recompiled runtime diverged:\n{stripped}"
        );
    }
}

#[test]
fn core_jdk_io_and_collection_subtypes_recover_and_recompile_identically() {
    compile_recover_recompile_and_compare(
        "platform-hierarchy-core",
        "probe",
        "PlatformHierarchyProbe",
        CORE_PLATFORM_HIERARCHY_SOURCE,
        "hello-reader|hello-writer|198|3|2:2:1:34:14\n",
    );
}

/// Metamorphic test: combines identifier renaming (package/class/method/local), value changes
/// (payloads, byte arrays, list sizes), and BCI offset shifts (extra control flow & arithmetic
/// prefixes before each widening call site). Structurally equivalent inputs must recover as
/// `Structured` and recompile to identical runtime behavior.
#[test]
fn metamorphic_renaming_revaluing_and_offset_shifts_preserve_recovery_and_runtime() {
    let variant_source = r##"package altpkg;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.Reader;
import java.io.StringReader;
import java.io.StringWriter;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;

public class ShiftedWideningVariant {
    static String drainReader(Reader src) throws IOException {
        StringBuilder acc = new StringBuilder();
        int next;
        while ((next = src.read()) != -1) {
            acc.append((char) next);
        }
        return acc.toString();
    }

    static void emitText(Writer dst, String chunk) throws IOException {
        dst.write(chunk);
        dst.flush();
    }

    static int checksum(InputStream stream) throws IOException {
        int acc = 0;
        int cur;
        while ((cur = stream.read()) != -1) {
            acc = acc * 3 + cur;
        }
        return acc;
    }

    static int countList(List<String> xs) {
        return xs.size();
    }

    static int countCollection(Collection<String> xs) {
        return xs.size();
    }

    static String shiftedPipeline(int seed, String prefix) throws IOException {
        // Prefix computations shift every downstream BCI offset relative to the base probe.
        int pad = (seed * 17) ^ 31;
        String tag = (pad & 1) == 0 ? prefix + "-even" : prefix + "-odd";

        StringReader sr = new StringReader(tag + ":" + pad);
        String fromReader = drainReader(sr);

        StringWriter sw = new StringWriter();
        emitText(sw, fromReader + "!");

        byte[] raw = ("XYZ" + seed).getBytes(StandardCharsets.UTF_8);
        int cs = checksum(new ByteArrayInputStream(raw));

        ArrayList<String> items = new ArrayList<String>();
        items.add("one");
        items.add("two");
        items.add("three");
        int nList = countList(items);
        int nColl = countCollection(items);

        return sw.toString() + "#" + cs + "#" + nList + "/" + nColl;
    }

    public static void main(String[] argv) throws IOException {
        System.out.println(shiftedPipeline(4, "delta"));
    }
}
"##;

    // 4 * 17 = 68; 68 ^ 31 = 91 (odd) -> tag = "delta-odd", fromReader = "delta-odd:91"
    // "XYZ4" bytes = [88, 89, 90, 52] -> (((88*3)+89)*3+90)*3+52 = ((264+89)*3+90)*3+52 = (1059+90)*3+52 = 3447+52 = 3499
    compile_recover_recompile_and_compare(
        "platform-hierarchy-metamorphic",
        "altpkg",
        "ShiftedWideningVariant",
        variant_source,
        "delta-odd:91!#3499#3/3\n",
    );
}

/// Out-of-table counterexamples (`UUID -> Comparable`, `DoubleAdder -> Number`) must stay refused
/// with `relation: Some(Missing)` under both Java 8 and Java 23 profiles.
#[test]
fn out_of_table_platform_subtypes_stay_refused_with_missing() {
    const NEGATIVE_SOURCE: &str = r#"package neg;

import java.util.UUID;
import java.util.concurrent.atomic.DoubleAdder;

public class OutOfTableNegatives {
    static <T extends Comparable<T>> T pickComparable(T a, T b) {
        return a.compareTo(b) >= 0 ? a : b;
    }

    static <T extends Number> double addNumbers(T a, T b) {
        return a.doubleValue() + b.doubleValue();
    }

    static Comparable compareUuid(UUID a, UUID b) {
        return pickComparable(a, b);
    }

    static double sumDoubleAdder(DoubleAdder a, DoubleAdder b) {
        return addNumbers(a, b);
    }
}
"#;

    let scratch = ScratchDir::new("platform-hierarchy-negatives");
    compile_java8(
        scratch.path(),
        &[("neg/OutOfTableNegatives.java", NEGATIVE_SOURCE)],
        false,
    );
    let class_bytes = fs::read(scratch.path().join("neg/OutOfTableNegatives.class")).unwrap();
    let jar = store_jar(&[(b"neg/OutOfTableNegatives.class", &class_bytes)]);
    let snapshot = open_snapshot(jar);

    for release in [8_u16, 23] {
        let report = recover_plain_jar(
            &snapshot,
            "neg/OutOfTableNegatives",
            release,
            SourceTarget::JAVA_8,
        );
        let uuid_method = report
            .methods
            .iter()
            .find(|m| m.item.name.raw().0 == b"compareUuid")
            .expect("compareUuid present");
        assert!(
            uuid_method.text.contains("@bytecode")
                && uuid_method.text.contains(
                    "presents `java.util.UUID` but the invocation requires `java.lang.Comparable` and this layer has no safe reference conversion evidence (relation: Some(Missing))"
                ),
            "release {release}: UUID -> Comparable must refuse with Missing:\n{}",
            uuid_method.text
        );

        let adder_method = report
            .methods
            .iter()
            .find(|m| m.item.name.raw().0 == b"sumDoubleAdder")
            .expect("sumDoubleAdder present");
        assert!(
            adder_method.text.contains("@bytecode")
                && adder_method.text.contains(
                    "presents `java.util.concurrent.atomic.DoubleAdder` but the invocation requires `java.lang.Number` and this layer has no safe reference conversion evidence (relation: Some(Missing))"
                ),
            "release {release}: DoubleAdder -> Number must refuse with Missing:\n{}",
            adder_method.text
        );
    }
}

/// Release-specific hierarchy isolation:
/// `ExecutorService -> AutoCloseable` (added in Java 19) and `ArrayList -> SequencedCollection`
/// (added in Java 21) resolve under `java_release: 23` but MUST be refused under `java_release: 8`.
#[test]
fn release_specific_jdk23_parents_do_not_bleed_into_java8_profile() {
    const RELEASE23_SOURCE: &str = r#"package reliso;

import java.util.ArrayList;
import java.util.SequencedCollection;
import java.util.concurrent.ExecutorService;

public class Release23Relations {
    static void closeOne(AutoCloseable c) {}

    static int sequencedSize(SequencedCollection<?> xs) {
        return xs.size();
    }

    static void passExecutor(ExecutorService svc) {
        closeOne(svc);
    }

    static int passList(ArrayList<String> list) {
        return sequencedSize(list);
    }
}
"#;

    let scratch = ScratchDir::new("platform-hierarchy-release-iso");
    compile_java_release(
        scratch.path(),
        "23",
        &[("reliso/Release23Relations.java", RELEASE23_SOURCE)],
    );
    let mut class_bytes = fs::read(scratch.path().join("reliso/Release23Relations.class")).unwrap();
    // Rewrite classfile major version (bytes 6..8) to 52 (Java 8) so the exact same bytecode
    // (plain `aload_0; invokestatic; return`) is accepted under both Java 8 and Java 23 profiles.
    assert_eq!(&class_bytes[0..4], &[0xCA, 0xFE, 0xBA, 0xBE]);
    class_bytes[6] = 0;
    class_bytes[7] = 52;

    let jar = store_jar(&[(b"reliso/Release23Relations.class", &class_bytes)]);
    let snapshot = open_snapshot(jar);

    let r23 = recover_plain_jar(
        &snapshot,
        "reliso/Release23Relations",
        23,
        SourceTarget::JAVA_8,
    );
    assert_all_methods_structured(&r23, "release 23 isolation");

    let r8 = recover_plain_jar(
        &snapshot,
        "reliso/Release23Relations",
        8,
        SourceTarget::JAVA_8,
    );
    let pass_exec = r8
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"passExecutor")
        .expect("passExecutor present");
    assert!(
        pass_exec.text.contains("@bytecode")
            && pass_exec.text.contains(
                "presents `java.util.concurrent.ExecutorService` but the invocation requires `java.lang.AutoCloseable`"
            ),
        "Java 8 profile must NOT resolve JDK 19+ ExecutorService -> AutoCloseable:\n{}",
        pass_exec.text
    );

    let pass_list = r8
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"passList")
        .expect("passList present");
    assert!(
        pass_list.text.contains("@bytecode")
            && pass_list.text.contains(
                "presents `java.util.ArrayList` but the invocation requires `java.util.SequencedCollection`"
            ),
        "Java 8 profile must NOT resolve JDK 21+ ArrayList -> SequencedCollection:\n{}",
        pass_list.text
    );
}

/// Build a valid minimal Java 8 classfile declaring `public class <this_name> extends <super_name>`
/// with no interfaces, fields, methods, or attributes.
fn minimal_classfile(this_name: &str, super_name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
    out.extend_from_slice(&0_u16.to_be_bytes()); // minor
    out.extend_from_slice(&52_u16.to_be_bytes()); // major (Java 8)
    out.extend_from_slice(&5_u16.to_be_bytes()); // cp_count = 5 (entries 1..=4)
    // #1 CONSTANT_Class -> #2
    out.push(7);
    out.extend_from_slice(&2_u16.to_be_bytes());
    // #2 CONSTANT_Utf8(this_name)
    out.push(1);
    out.extend_from_slice(&(this_name.len() as u16).to_be_bytes());
    out.extend_from_slice(this_name.as_bytes());
    // #3 CONSTANT_Class -> #4
    out.push(7);
    out.extend_from_slice(&4_u16.to_be_bytes());
    // #4 CONSTANT_Utf8(super_name)
    out.push(1);
    out.extend_from_slice(&(super_name.len() as u16).to_be_bytes());
    out.extend_from_slice(super_name.as_bytes());
    out.extend_from_slice(&0x0021_u16.to_be_bytes()); // ACC_PUBLIC | ACC_SUPER
    out.extend_from_slice(&1_u16.to_be_bytes()); // this_class = #1
    out.extend_from_slice(&3_u16.to_be_bytes()); // super_class = #3
    out.extend_from_slice(&0_u16.to_be_bytes()); // interfaces_count
    out.extend_from_slice(&0_u16.to_be_bytes()); // fields_count
    out.extend_from_slice(&0_u16.to_be_bytes()); // methods_count
    out.extend_from_slice(&0_u16.to_be_bytes()); // attributes_count
    out
}

/// Semantics-breaking counterexample: when the JAR physically shadows `java/io/StringReader`
/// with a class whose header declares `extends java/lang/Object` (NOT `java/io/Reader`),
/// the platform direct-parent table MUST NOT override the physical class header.
#[test]
fn physical_shadow_header_overrides_platform_parent_table() {
    const CALLER_SOURCE: &str = r#"package shadow;

import java.io.Reader;
import java.io.StringReader;

public class ShadowReaderCaller {
    static void consume(Reader r) {}

    static void call(String s) {
        consume(new StringReader(s));
    }
}
"#;

    let scratch = ScratchDir::new("platform-hierarchy-shadow");
    compile_java8(
        scratch.path(),
        &[("shadow/ShadowReaderCaller.java", CALLER_SOURCE)],
        false,
    );
    let caller_bytes: PathBuf = scratch.path().join("shadow/ShadowReaderCaller.class");
    let caller_bytes = fs::read(caller_bytes).unwrap();

    // Control: without shadow, clean absence allows platform table proof (`Structured`).
    let clean_jar = store_jar(&[(b"shadow/ShadowReaderCaller.class", &caller_bytes)]);
    let clean_snapshot = open_snapshot(clean_jar);
    let clean_report = recover_plain_jar(
        &clean_snapshot,
        "shadow/ShadowReaderCaller",
        8,
        SourceTarget::JAVA_8,
    );
    assert_all_methods_structured(&clean_report, "clean StringReader control");

    // Counterexample: physical `java/io/StringReader` extends `java/lang/Object`, NOT `Reader`.
    let shadow_string_reader = minimal_classfile("java/io/StringReader", "java/lang/Object");
    let shadow_jar = store_jar(&[
        (b"shadow/ShadowReaderCaller.class", &caller_bytes),
        (b"java/io/StringReader.class", &shadow_string_reader),
    ]);
    let shadow_snapshot = open_snapshot(shadow_jar);
    let shadow_report = recover_plain_jar(
        &shadow_snapshot,
        "shadow/ShadowReaderCaller",
        8,
        SourceTarget::JAVA_8,
    );
    let call_method = shadow_report
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"call")
        .expect("call method present");
    assert!(
        call_method.text.contains("@bytecode")
            && call_method.text.contains(
                "presents `java.io.StringReader` but the invocation requires `java.io.Reader`"
            ),
        "physical shadow header must prevent platform table from proving StringReader <: Reader:\n{}",
        call_method.text
    );
}
