//! `type-immediate-functional-receivers`: three frozen Java 8 classes exercise direct functional
//! receivers and the already-typed local control through the public class-source entry point.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const DIRECT_ARRAY: &[u8] = include_bytes!(
    "fixtures/p3-immediate-functional-receivers/v8/direct-array/DirectArrayCtorRef.class"
);
const DIRECT_METHOD: &[u8] = include_bytes!(
    "fixtures/p3-immediate-functional-receivers/v8/direct-method/DirectMethodRef.class"
);
const BOUND_CONTROL: &[u8] = include_bytes!(
    "fixtures/p3-immediate-functional-receivers/v8/bound-control/BoundFunctionalReceiver.class"
);

#[derive(Clone, Debug)]
enum TestCpEntry {
    Utf8(String),
    Class(u16),
    NameAndType(u16),
    Member(u16, u16),
    MethodHandle { kind_offset: usize, reference: u16 },
    Other,
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> usize {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize
}

fn test_constant_pool(bytes: &[u8]) -> (Vec<Option<TestCpEntry>>, usize) {
    let count = usize::from(u16_at(bytes, 8));
    let mut pool = vec![None; count];
    let mut cursor = 10;
    let mut index = 1;
    while index < count {
        let tag = bytes[cursor];
        cursor += 1;
        let entry = match tag {
            1 => {
                let length = usize::from(u16_at(bytes, cursor));
                cursor += 2;
                let value = String::from_utf8_lossy(&bytes[cursor..cursor + length]).into_owned();
                cursor += length;
                TestCpEntry::Utf8(value)
            }
            7 => {
                let class = u16_at(bytes, cursor);
                cursor += 2;
                TestCpEntry::Class(class)
            }
            9..=11 => {
                let class = u16_at(bytes, cursor);
                let name_type = u16_at(bytes, cursor + 2);
                cursor += 4;
                TestCpEntry::Member(class, name_type)
            }
            12 => {
                let name = u16_at(bytes, cursor);
                let descriptor = u16_at(bytes, cursor + 2);
                cursor += 4;
                let _ = descriptor;
                TestCpEntry::NameAndType(name)
            }
            15 => {
                let kind_offset = cursor;
                let reference = u16_at(bytes, cursor + 1);
                cursor += 3;
                TestCpEntry::MethodHandle {
                    kind_offset,
                    reference,
                }
            }
            3 | 4 | 17 | 18 => {
                cursor += 4;
                TestCpEntry::Other
            }
            5 | 6 => {
                cursor += 8;
                pool[index] = Some(TestCpEntry::Other);
                index += 1;
                TestCpEntry::Other
            }
            8 | 16 | 19 | 20 => {
                cursor += 2;
                TestCpEntry::Other
            }
            _ => panic!("unexpected classfile constant-pool tag {tag}"),
        };
        pool[index] = Some(entry);
        index += 1;
    }
    (pool, cursor)
}

fn cp_utf8(pool: &[Option<TestCpEntry>], index: u16) -> &str {
    match pool[usize::from(index)].as_ref().unwrap() {
        TestCpEntry::Utf8(value) => value,
        other => panic!("expected UTF8 entry, got {other:?}"),
    }
}

fn method_handle_kind_offset(bytes: &[u8], target_name: &str) -> usize {
    let (pool, _) = test_constant_pool(bytes);
    for entry in pool.iter().flatten() {
        let TestCpEntry::MethodHandle {
            kind_offset,
            reference,
        } = entry
        else {
            continue;
        };
        let Some(TestCpEntry::Member(class_index, name_type_index)) =
            pool[usize::from(*reference)].as_ref()
        else {
            continue;
        };
        let TestCpEntry::Class(class_name_index) =
            pool[usize::from(*class_index)].as_ref().unwrap()
        else {
            continue;
        };
        let TestCpEntry::NameAndType(name_index) =
            pool[usize::from(*name_type_index)].as_ref().unwrap()
        else {
            continue;
        };
        let _ = cp_utf8(&pool, *class_name_index);
        if cp_utf8(&pool, *name_index) == target_name {
            return *kind_offset;
        }
    }
    panic!("classfile has no method handle for {target_name}");
}

fn lambda_helper_name(bytes: &[u8], source_method: &str) -> String {
    lambda_helper_declaration(bytes, source_method).0
}

fn lambda_helper_declaration(bytes: &[u8], source_method: &str) -> (String, String) {
    let (pool, mut cursor) = test_constant_pool(bytes);
    cursor += 6;
    let interface_count = usize::from(u16_at(bytes, cursor));
    cursor += 2 + interface_count * 2;
    let fields_count = usize::from(u16_at(bytes, cursor));
    cursor += 2;
    for _ in 0..fields_count {
        let attributes = usize::from(u16_at(bytes, cursor + 6));
        cursor += 8;
        for _ in 0..attributes {
            let length = u32_at(bytes, cursor + 2);
            cursor += 6 + length;
        }
    }
    let methods_count = usize::from(u16_at(bytes, cursor));
    cursor += 2;
    let prefix = format!("lambda${source_method}$");
    let mut helper = None;
    for _ in 0..methods_count {
        let name_index = u16_at(bytes, cursor + 2);
        let attributes = usize::from(u16_at(bytes, cursor + 6));
        let name = cp_utf8(&pool, name_index);
        if name.starts_with(&prefix) {
            assert_ne!(u16_at(bytes, cursor) & 0x1000, 0, "the helper is synthetic");
            let descriptor = cp_utf8(&pool, u16_at(bytes, cursor + 4));
            assert!(
                helper
                    .replace((name.to_owned(), descriptor.to_owned()))
                    .is_none(),
                "{source_method} has more than one lambda helper in the fixture"
            );
        }
        cursor += 8;
        for _ in 0..attributes {
            let length = u32_at(bytes, cursor + 2);
            cursor += 6 + length;
        }
    }
    helper.unwrap_or_else(|| panic!("classfile has no lambda helper for {source_method}"))
}

fn mutate_method_flag(bytes: &mut [u8], target_name: &str, mask: u16) {
    let (pool, mut cursor) = test_constant_pool(bytes);
    cursor += 6;
    let interface_count = usize::from(u16_at(bytes, cursor));
    cursor += 2 + interface_count * 2;
    let fields_count = usize::from(u16_at(bytes, cursor));
    cursor += 2;
    for _ in 0..fields_count {
        let attributes = usize::from(u16_at(bytes, cursor + 6));
        cursor += 8;
        for _ in 0..attributes {
            let length = u32_at(bytes, cursor + 2);
            cursor += 6 + length;
        }
    }
    let methods_count = usize::from(u16_at(bytes, cursor));
    cursor += 2;
    for _ in 0..methods_count {
        let flags_offset = cursor;
        let name_index = u16_at(bytes, cursor + 2);
        let attributes = usize::from(u16_at(bytes, cursor + 6));
        cursor += 8;
        if cp_utf8(&pool, name_index) == target_name {
            let flags = u16_at(bytes, flags_offset) ^ mask;
            bytes[flags_offset..flags_offset + 2].copy_from_slice(&flags.to_be_bytes());
            return;
        }
        for _ in 0..attributes {
            let length = u32_at(bytes, cursor + 2);
            cursor += 6 + length;
        }
    }
    panic!("classfile has no method {target_name}");
}

struct Fixture {
    name: &'static str,
    class: &'static str,
    runner: &'static str,
    runner_name: &'static str,
    bytes: &'static [u8],
    output: &'static str,
}

const FIXTURES: [Fixture; 3] = [
    Fixture {
        name: "direct-array",
        class: "DirectArrayCtorRef",
        runner: include_str!(
            "fixtures/p3-immediate-functional-receivers/v8/direct-array/DirectArrayCtorRunner.java"
        ),
        runner_name: "DirectArrayCtorRunner",
        bytes: DIRECT_ARRAY,
        output: "0\n3\njava.lang.NegativeArraySizeException\n",
    },
    Fixture {
        name: "direct-method",
        class: "DirectMethodRef",
        runner: include_str!(
            "fixtures/p3-immediate-functional-receivers/v8/direct-method/DirectMethodRunner.java"
        ),
        runner_name: "DirectMethodRunner",
        bytes: DIRECT_METHOD,
        output: "0\n3\n7\n",
    },
    Fixture {
        name: "bound-control",
        class: "BoundFunctionalReceiver",
        runner: include_str!(
            "fixtures/p3-immediate-functional-receivers/v8/bound-control/BoundFunctionalRunner.java"
        ),
        runner_name: "BoundFunctionalRunner",
        bytes: BOUND_CONTROL,
        output: "0|0\n3|3\njava.lang.NegativeArraySizeException|1\n",
    },
];

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are bounded")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("the committed fixture opens as a standalone class")
}

fn request(snapshot: &ArtifactSnapshot, class: &str) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_string()),
        },
    }
}

fn class_source(
    snapshot: &ArtifactSnapshot,
    class: &str,
    evidence: &RecoveryEvidenceRequest,
) -> ClassSourceReport {
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request(snapshot, class),
            evidence,
            &mut budget(),
        )
        .expect("the fixture's class-source request is valid")
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!(
            "one standalone class selects exactly once, got {} candidates",
            candidates.candidates.len()
        ),
        OperationOutcome::Incomplete(candidates) => panic!(
            "the bounded fixture request completes, got {} candidates",
            candidates.candidates.len()
        ),
    }
}

/// The same `.class` bytes as the only stored entry of one plain JAR.
///
/// Expression-companion omission needs `PlainJar`'s single ordinary archive root. A
/// `SingleClass` snapshot is an open domain and cannot prove that closure.
fn open_plain_jar(class: &str, bytes: &[u8]) -> ArtifactSnapshot {
    let name = format!("{class}.class");
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        let (mut entry, config) = archive
            .new_file(EntryPath::verbatim(name.into_bytes()))
            .compression_method(CompressionMethod::new(0))
            .start()
            .expect("the single class entry starts");
        let mut writer = config.wrap(&mut entry);
        writer
            .write_all(bytes)
            .expect("the class bytes are stored unchanged");
        let (_, descriptor) = writer.finish().expect("the class entry closes");
        entry.finish(descriptor).expect("the class entry finishes");
        archive.finish().expect("the single-class jar finishes");
    }
    Engine::new()
        .open(ArtifactInput::bytes(output.into_inner()), &mut budget())
        .expect("the single-class plain jar opens")
}

fn closed_class_source(
    snapshot: &ArtifactSnapshot,
    class: &str,
    evidence: &RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let mut request = request(snapshot, class);
    request.environment.policy = EnvironmentPolicy::PlainJar;
    match Engine::new()
        .class_source_with_evidence(slice::from_ref(snapshot), &request, evidence, &mut budget())
        .expect("the fixture's closed-jar class-source request is valid")
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!(
            "one plain-jar class selects exactly once, got {} candidates",
            candidates.candidates.len()
        ),
        OperationOutcome::Incomplete(candidates) => panic!(
            "the bounded closed-jar request completes, got {} candidates",
            candidates.candidates.len()
        ),
    }
}

fn body<'a>(report: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("no method `{name}` in the fixture"));
    match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!("`{name}` was not recovered: {other:?}"),
    }
}

fn method_identity(
    snapshot: &ArtifactSnapshot,
    name: &[u8],
    descriptor: &[u8],
) -> PhysicalMethodId {
    let header = Engine::new()
        .inspect_header(
            snapshot,
            ClassTarget::Root,
            &mut budget(),
            InspectionMode::Strict,
        )
        .expect("the fixture header is readable");
    PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: header.source.class_bytes,
            variant: PhysicalVariant::Base,
        },
        name: JvmBytes(name.to_vec()),
        descriptor: JvmBytes(descriptor.to_vec()),
    }
}

fn recover_method(
    snapshot: &ArtifactSnapshot,
    _source_target: crate::SourceTarget,
    identity: &PhysicalMethodId,
    evidence: &RecoveryEvidenceRequest,
    budget: &mut Budget,
) -> OperationOutcome<MethodRecoveryReport> {
    let request = MethodOperationRequest {
        method: MethodRef::Method {
            method: identity.clone(),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_string()),
        },
    };
    Engine::new()
        .recover_target_with_evidence(
            slice::from_ref(snapshot),
            jarde::SourceTarget::JAVA_8,
            &request,
            evidence,
            budget,
        )
        .expect("the physical method request is valid")
}

fn assert_no_partial_java_body(outcome: OperationOutcome<MethodRecoveryReport>, label: &str) {
    match outcome {
        OperationOutcome::Incomplete(_) => {}
        OperationOutcome::Ambiguous(candidates) => panic!(
            "the standalone method identity is not ambiguous: {} candidates",
            candidates.candidates.len()
        ),
        OperationOutcome::Performed(report) => {
            let recovery = report.recovered.recovery();
            if recovery.produced() {
                assert_eq!(
                    recovery.representation,
                    Representation::Bytecode,
                    "{label} may publish a whole quote, never a partial Java receiver cast:\n{}",
                    recovery.text
                );
                assert!(recovery.text.contains("@bytecode"), "{label}");
            } else {
                assert!(recovery.text.is_empty(), "{label} published partial text");
            }
            assert!(
                recovery.source_map.is_empty(),
                "{label} published a partial map"
            );
        }
    }
}

fn compile_and_run(directory: &Path, runner_name: &str) -> String {
    let compile = Command::new("javac")
        .args(["--release", "8", "-classpath"])
        .arg(directory)
        .arg("-d")
        .arg(directory)
        .arg(directory.join(format!("{runner_name}.java")))
        .output()
        .expect("JDK javac is available for the complete-class regression");
    assert!(
        compile.status.success(),
        "javac rejected the complete source:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let output = Command::new("java")
        .args(["-Xverify:all", "-classpath"])
        .arg(directory)
        .arg(runner_name)
        .output()
        .expect("JDK java is available for the complete-class regression");
    assert!(
        output.status.success(),
        "the Java 8 runner failed verification or execution:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the fixture output is UTF-8")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-p3-immediate-receiver-{}-{nonce}-{id}",
            std::process::id(),
        ));
        fs::create_dir_all(&path).expect("create a JDK comparison directory");
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).expect("create a JDK comparison case directory");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_receiver_cast_origin(
    report: &RecoveryReport,
    target: &str,
    factory_bci: u32,
    call_bci: u32,
) {
    let cast = report
        .source_map
        .segments()
        .iter()
        .find(|segment| {
            let text = segment.text(&report.text);
            text.contains(target)
                && (text.contains(" -> ") || text.contains("::"))
                && !text.contains(".apply")
                && !text.contains("applyAsInt")
        })
        .unwrap_or_else(|| panic!("no mapped receiver cast to `{target}`:\n{}", report.text));
    let origin = cast.origin();
    assert_eq!(origin.primary().bci(), factory_bci);
    assert!(
        origin.primary().cp().is_some(),
        "factory BCI keeps its pool entry"
    );
    assert_eq!(
        origin
            .derived()
            .iter()
            .map(|anchor| anchor.bci())
            .collect::<Vec<_>>(),
        [call_bci],
        "the call is the cast's only derived origin; no checkcast BCI is invented"
    );
}

#[test]
fn all_three_frozen_classes_keep_typed_immediate_receivers_and_compile_whole() {
    let scratch = Scratch::new();
    for fixture in &FIXTURES {
        let snapshot = open(fixture.bytes);
        let essential = class_source(
            &snapshot,
            fixture.class,
            &RecoveryEvidenceRequest::essential(),
        );
        let complete = class_source(&snapshot, fixture.class, &RecoveryEvidenceRequest::all());
        assert_eq!(
            essential.text, complete.text,
            "{} source is independent of evidence selection",
            fixture.name
        );

        match fixture.name {
            "direct-array" => {
                let essential_body = body(&essential, "make");
                let all_body = body(&complete, "make");
                assert!(all_body.text.contains("java.util.function.IntFunction"));
                assert!(all_body.text.contains(".apply(n)"));
                assert!(
                    all_body.text.contains("lambda$make$0"),
                    "synthetic helper remains"
                );
                assert!(essential_body.source_map.is_empty());
                assert_receiver_cast_origin(all_body, "java.util.function.IntFunction", 0, 6);
            }
            "direct-method" => {
                let essential_body = body(&essential, "abs");
                let all_body = body(&complete, "abs");
                assert!(
                    all_body
                        .text
                        .contains("java.util.function.IntUnaryOperator")
                );
                assert!(all_body.text.contains(".applyAsInt(n)"));
                assert!(essential_body.source_map.is_empty());
                assert_receiver_cast_origin(all_body, "java.util.function.IntUnaryOperator", 0, 6);
            }
            "bound-control" => {
                for name in ["array", "method"] {
                    let local_body = body(&complete, name);
                    assert!(local_body.text.contains(" f = "));
                    assert!(!local_body.text.contains("((java.util.function."));
                    assert!(body(&essential, name).source_map.is_empty());
                }
            }
            _ => unreachable!(),
        }

        let original = scratch.child(&format!("{}-original", fixture.name));
        fs::write(
            original.join(format!("{}.class", fixture.class)),
            fixture.bytes,
        )
        .expect("write the frozen original class");
        fs::write(
            original.join(format!("{}.java", fixture.runner_name)),
            fixture.runner,
        )
        .expect("write the source-only runner");
        assert_eq!(
            compile_and_run(&original, fixture.runner_name),
            fixture.output,
            "{} original class output",
            fixture.name
        );

        let recovered = scratch.child(&format!("{}-jarde", fixture.name));
        fs::write(
            recovered.join(format!("{}.java", fixture.class)),
            &complete.text,
        )
        .expect("write the unmodified Jarde class source");
        fs::write(
            recovered.join(format!("{}.java", fixture.runner_name)),
            fixture.runner,
        )
        .expect("write the source-only runner");
        assert_eq!(
            compile_and_run(&recovered, fixture.runner_name),
            fixture.output,
            "{} recovered complete class output",
            fixture.name
        );
    }
}

#[test]
fn class_source_projects_array_constructor_atomically_with_same_named_helper() {
    let scratch = Scratch::new();
    let original = scratch.child("array-maker-original");
    fs::write(
        original.join("ArrayCtorSubject.java"),
        "public class ArrayCtorSubject {\n\
             static ArrayMaker arrayCtor() { return int[]::new; }\n\
             static int run() { return arrayCtor().make(7).length; }\n\
         }\n",
    )
    .expect("write the Java 8 array-maker fixture");
    fs::write(
        original.join("ArrayMaker.java"),
        "interface ArrayMaker { int[] make(Integer n); }\n",
    )
    .expect("write the Java 8 functional interface");
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("ArrayMaker.java"))
        .arg(original.join("ArrayCtorSubject.java"))
        .output()
        .expect("JDK javac is available for the array-maker fixture");
    assert!(
        compile.status.success(),
        "javac rejected the original fixture:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join("ArrayCtorSubject.class"))
        .expect("javac writes the array-maker class");
    let snapshot = open(&bytes);
    let recovered = class_source(
        &snapshot,
        "ArrayCtorSubject",
        &RecoveryEvidenceRequest::all(),
    );
    let array_ctor = body(&recovered, "arrayCtor");
    assert!(
        !recovered.text.contains("int[]::new"),
        "a standalone class is not a closed jar, so the call stays on the physical helper:\n{}",
        recovered.text
    );
    assert!(
        recovered.text.contains("lambda$arrayCtor$0"),
        "the physical helper stays in the assembled text:\n{}",
        recovered.text
    );
    assert!(array_ctor.text.contains("lambda$arrayCtor$0"));
    assert!(!array_ctor.text.contains("int[]::new"));
    assert!(
        recovered.methods.iter().any(|method| {
            method.item.name.raw().0 == b"lambda$arrayCtor$0"
                && method.text.contains("lambda$arrayCtor$0")
        }),
        "the physical synthetic helper remains in the method report"
    );

    let emitted = scratch.child("array-maker-emitted");
    fs::write(emitted.join("ArrayCtorSubject.java"), &recovered.text)
        .expect("write the reconstructed array-maker class");
    fs::write(
        emitted.join("ArrayMaker.java"),
        "interface ArrayMaker { int[] make(Integer n); }\n",
    )
    .expect("write the SAM declaration");
    fs::write(
        emitted.join("ArrayCtorRunner.java"),
        "public class ArrayCtorRunner { public static void main(String[] args) { System.out.println(ArrayCtorSubject.run()); } }\n",
    )
    .expect("write the execution runner");
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("ArrayMaker.java"))
        .arg(emitted.join("ArrayCtorSubject.java"))
        .arg(emitted.join("ArrayCtorRunner.java"))
        .output()
        .expect("JDK javac is available for reconstructed-source validation");
    assert!(
        recompile.status.success(),
        "javac rejected the reconstructed whole source:\n{}\n{}",
        recovered.text,
        String::from_utf8_lossy(&recompile.stderr)
    );
    let original_runner = scratch.child("array-maker-original-run");
    fs::copy(
        original.join("ArrayCtorSubject.class"),
        original_runner.join("ArrayCtorSubject.class"),
    )
    .expect("copy the original physical subject class");
    fs::copy(
        original.join("ArrayMaker.class"),
        original_runner.join("ArrayMaker.class"),
    )
    .expect("copy the original SAM class");
    fs::write(
        original_runner.join("ArrayCtorRunner.java"),
        "public class ArrayCtorRunner { public static void main(String[] args) { System.out.println(ArrayCtorSubject.run()); } }\n",
    )
    .expect("write the execution runner beside the original class");
    let original_runner_compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-classpath"])
        .arg(&original_runner)
        .arg("-d")
        .arg(&original_runner)
        .arg(original_runner.join("ArrayCtorRunner.java"))
        .output()
        .expect("JDK javac is available for the original execution runner");
    assert!(
        original_runner_compile.status.success(),
        "javac rejected the original execution runner:\n{}",
        String::from_utf8_lossy(&original_runner_compile.stderr)
    );
    let original_execution = Command::new("java")
        .args(["-Xverify:all", "-classpath"])
        .arg(&original_runner)
        .arg("ArrayCtorRunner")
        .output()
        .expect("JDK java is available for original execution");
    assert!(original_execution.status.success());
    assert_eq!(String::from_utf8_lossy(&original_execution.stdout), "7\n");
    let execution = Command::new("java")
        .args(["-Xverify:all", "-classpath"])
        .arg(&emitted)
        .arg("ArrayCtorRunner")
        .output()
        .expect("JDK java is available for the reconstructed-source execution");
    assert!(
        execution.status.success(),
        "the reconstructed program failed verification or execution:\n{}",
        String::from_utf8_lossy(&execution.stderr)
    );
    assert_eq!(execution.stdout, original_execution.stdout);
}

#[test]
fn raw_function_array_constructor_keeps_its_physical_helper_and_lambda_site() {
    let snapshot = open(include_bytes!(
        "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/boxed-sam-adaptations/v8/BoxedSamProbe.class"
    ));
    let recovered = class_source(&snapshot, "BoxedSamProbe", &RecoveryEvidenceRequest::all());
    let method = recovered
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"arrayCtor")
        .expect("the frozen probe has its boxed array-constructor method");
    let declaration = method.declaration.as_deref().unwrap_or_default();
    assert!(
        declaration.contains("java.util.function.Function"),
        "{declaration}"
    );
    assert!(
        !declaration.contains('<'),
        "the frozen target remains raw: {declaration}"
    );
    assert!(
        !recovered.text.contains("int[]::new"),
        "raw Function's Object SAM input is not sufficient evidence for array projection:\n{}",
        recovered.text
    );
    assert!(recovered.text.contains("lambda$arrayCtor$0"));
    assert!(recovered.methods.iter().any(|method| {
        method.item.name.raw().0 == b"lambda$arrayCtor$0"
            && method.text.contains("lambda$arrayCtor$0")
    }));
    let body = body(&recovered, "arrayCtor");
    assert!(body.text.contains("lambda$arrayCtor$0"), "{}", body.text);
}

#[test]
fn array_constructor_projection_budget_stop_keeps_method_and_helper_together() {
    let scratch = Scratch::new();
    let source = scratch.child("array-maker-budget-original");
    fs::write(
        source.join("ArrayCtorSubject.java"),
        "public class ArrayCtorSubject { static ArrayMaker arrayCtor() { return int[]::new; } }\n",
    )
    .expect("write the array-maker subject");
    fs::write(
        source.join("ArrayMaker.java"),
        "interface ArrayMaker { int[] make(Integer n); }\n",
    )
    .expect("write the SAM declaration");
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&source)
        .arg(source.join("ArrayMaker.java"))
        .arg(source.join("ArrayCtorSubject.java"))
        .output()
        .expect("JDK javac is available for the budget fixture");
    assert!(compile.status.success());
    let bytes = fs::read(source.join("ArrayCtorSubject.class")).expect("read javac fixture");
    let snapshot = open(&bytes);
    let complete = class_source(
        &snapshot,
        "ArrayCtorSubject",
        &RecoveryEvidenceRequest::all(),
    );
    let mut limits = complete.limits.clone();
    limits.ir_items = complete.usage.ir_items.saturating_sub(1);
    let mut constrained = Budget::new(limits);
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request(&snapshot, "ArrayCtorSubject"),
            &RecoveryEvidenceRequest::all(),
            &mut constrained,
        )
        .expect("a class-source budget stop returns its partial report");
    let OperationOutcome::Performed(report) = outcome else {
        panic!("the stopped class-source request keeps its report: {outcome:?}");
    };
    assert!(!report.text.contains("int[]::new"));
    assert!(report.text.contains("lambda$arrayCtor$0"));
    let array_ctor = body(&report, "arrayCtor");
    assert!(array_ctor.text.contains("lambda$arrayCtor$0"));
}

/// [`open_plain_jar`] with the SAM interface stored beside the subject: the closed-jar omission
/// proof needs every class the subject's pool names to be present in the same archive.
fn open_plain_jar_pair(
    class: &str,
    subject: &[u8],
    sam: &str,
    sam_bytes: &[u8],
) -> ArtifactSnapshot {
    plain_jar_classes(&[(class, subject), (sam, sam_bytes)])
}

fn plain_jar_classes(classes: &[(&str, &[u8])]) -> ArtifactSnapshot {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in classes {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(format!("{name}.class").into_bytes()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("the class entry starts");
            let mut writer = config.wrap(&mut entry);
            writer
                .write_all(bytes)
                .expect("the class bytes are stored unchanged");
            let (_, descriptor) = writer.finish().expect("the class entry closes");
            entry.finish(descriptor).expect("the class entry finishes");
        }
        archive.finish().expect("the two-class jar finishes");
    }
    Engine::new()
        .open(ArtifactInput::bytes(output.into_inner()), &mut budget())
        .expect("the two-class plain jar opens")
}

/// One boxed array-maker class whose method shares one javac lambda helper between the direct
/// returns of its two `if/else` arms: javac names the helper after the method.
fn compile_shared_array_helper(
    directory: &Path,
    class: &str,
    method: &str,
    choose_body: &str,
    sam: &str,
    element: &str,
) -> (Vec<u8>, Vec<u8>) {
    fs::write(
        directory.join(format!("{sam}.java")),
        format!("public interface {sam} {{ {element}[] make(Integer n); }}\n"),
    )
    .unwrap();
    fs::write(
        directory.join(format!("{class}.java")),
        format!(
            "public class {class} {{\n  public static {sam} {method}(boolean f) {{ {choose_body} }}\n}}\n"
        ),
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(directory)
        .arg(directory.join(format!("{sam}.java")))
        .arg(directory.join(format!("{class}.java")))
        .output()
        .expect("JDK javac is available for the shared array-helper fixture");
    assert!(
        compile.status.success(),
        "javac rejected {class}:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    (
        fs::read(directory.join(format!("{class}.class"))).unwrap(),
        fs::read(directory.join(format!("{sam}.class"))).unwrap(),
    )
}

#[test]
fn two_branch_direct_returns_of_one_shared_array_helper_project_in_one_emission() {
    let scratch = Scratch::new();
    let runner = |class: &str, method: &str, sam: &str| {
        format!(
            "public class Runner {{ public static void main(String[] args) throws Exception {{\n\
             \x20 {sam} t = ({sam}) Class.forName(\"{class}\").getMethod(\"{method}\", boolean.class).invoke(null, true);\n\
             \x20 {sam} f = ({sam}) Class.forName(\"{class}\").getMethod(\"{method}\", boolean.class).invoke(null, false);\n\
             \x20 System.out.println(t.make(3).length + \" \" + f.make(5).length);\n\
             \x20 for ({sam} m : new {sam}[] {{t, f}}) {{\n\
             \x20   try {{ m.make(null); throw new AssertionError(\"null\"); }} catch (NullPointerException e) {{ System.out.println(\"NPE\"); }}\n\
             \x20   try {{ m.make(-1); throw new AssertionError(\"negative\"); }} catch (NegativeArraySizeException e) {{ System.out.println(\"NASE\"); }}\n\
             \x20 }}\n\
             }}}}\n"
        )
    };
    // A renamed class/method/parameter, a longer condition (both sites shift by one BCI) and a
    // different element type with swapped arms are all the same structural proof; no site is
    // chosen by its order in the candidate list.
    // (class, method, javac condition, recovered condition, SAM, javac element, recovered array
    // type, physical site BCIs)
    for (class, method, condition, spelled, sam, element, array_type, bcis) in [
        (
            "BoxedMulti",
            "choose",
            "f",
            "arg0",
            "ArrayMaker",
            "int",
            "int",
            [4, 10],
        ),
        (
            "RenamedPicker",
            "pick",
            "f == f",
            "arg0 == arg0",
            "ArrayMaker",
            "int",
            "int",
            [5, 11],
        ),
        (
            "SwappedArms",
            "select",
            "!f",
            "!arg0",
            "WordMaker",
            "String",
            "java.lang.String",
            [4, 10],
        ),
    ] {
        let original = scratch.child(&format!("{class}-original"));
        let (bytes, maker) = compile_shared_array_helper(
            &original,
            class,
            method,
            &format!("if ({condition}) return {element}[]::new; else return {element}[]::new;"),
            sam,
            element,
        );
        let helper = lambda_helper_name(&bytes, method);
        // An open scope keeps the physical helper beside both ordinary lambdas.
        let open_scope = class_source(&open(&bytes), class, &RecoveryEvidenceRequest::all());
        assert!(
            !open_scope.text.contains("::new") && open_scope.text.contains(&helper),
            "an open scope keeps the physical helper:\n{}",
            open_scope.text
        );
        let snapshot = open_plain_jar_pair(class, &bytes, sam, &maker);
        let recovered = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
        assert!(
            recovered
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.severity != model::DiagnosticSeverity::Error),
            "{class}: {:?}",
            recovered.diagnostics
        );
        // The method report keeps the physical member and the ordinary lambda text, and its two
        // lambda records share one constant-pool entry and one bootstrap row: only the BCIs
        // differ, so the pool alone cannot tell the sites apart.
        let choose = body(&recovered, method);
        assert!(
            !choose.text.contains("::new") && choose.text.contains(&helper),
            "the method report keeps the ordinary lambda text:\n{}",
            choose.text
        );
        let mut sites: Vec<(u32, u16, u16)> = choose
            .lambdas
            .iter()
            .map(|lambda| (lambda.use_site, lambda.site_cp, lambda.bootstrap_index))
            .collect();
        sites.sort();
        assert_eq!(sites.len(), 2, "{class}: {:?}", choose.lambdas);
        assert_ne!(
            sites[0].0, sites[1].0,
            "{class}: the two sites have different BCIs"
        );
        assert_eq!(
            sites[0].1, sites[1].1,
            "{class}: one shared constant-pool entry"
        );
        assert_eq!(sites[0].2, sites[1].2, "{class}: one shared bootstrap row");
        assert_eq!(
            sites.iter().map(|site| site.0).collect::<Vec<_>>(),
            bcis.to_vec(),
            "{class}: the sites are anchored at their own physical BCIs"
        );
        assert!(
            recovered.text.contains(&format!(
                "projected 2 array-constructor site(s) at {:?} from exact helper",
                sites.iter().map(|site| site.0).collect::<Vec<_>>()
            )) && recovered.text.contains("omitted physical helper"),
            "{class}:\n{}",
            recovered.text
        );
        let plain = recovered
            .text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        // Only the two expressions change: the condition, the branch and both returns stay.
        assert!(
            plain.contains(&format!(
                "if ({spelled}) {{\n            return {array_type}[]::new;\n        }} else {{\n            return {array_type}[]::new;\n        }}\n    }}\n}}"
            )),
            "{class}: only the two expressions change:\n{plain}"
        );
        assert_eq!(plain.matches("::new").count(), 2, "{class}:\n{plain}");
        assert!(
            !plain.contains(&helper) && !plain.contains("->"),
            "the helper and both lambda calls leave the class source:\n{plain}"
        );
        assert!(
            recovered
                .methods
                .iter()
                .any(|member| member.item.name.raw().0 == helper.as_bytes()
                    && member.text.contains(&helper)),
            "{class}: the physical helper stays in the method report:\n{}",
            recovered.text
        );

        // Both executions: the original bytecode and the complete recovered text, recompiled as
        // Java 8 exactly as written (markers are comments).
        let original_run = scratch.child(&format!("{class}-run-original"));
        for file in [format!("{class}.class"), format!("{sam}.class")] {
            fs::copy(original.join(&file), original_run.join(&file)).unwrap();
        }
        fs::write(original_run.join("Runner.java"), runner(class, method, sam)).unwrap();
        let expected = compile_and_run(&original_run, "Runner");
        assert_eq!(expected, "3 5\nNPE\nNASE\nNPE\nNASE\n", "{class} original");
        let emitted = scratch.child(&format!("{class}-emitted"));
        fs::write(emitted.join(format!("{class}.java")), &recovered.text).unwrap();
        fs::copy(
            original.join(format!("{sam}.java")),
            emitted.join(format!("{sam}.java")),
        )
        .unwrap();
        fs::write(emitted.join("Runner.java"), runner(class, method, sam)).unwrap();
        let compile = Command::new("javac")
            .args(["--release", "8", "-g:none", "-d"])
            .arg(&emitted)
            .arg(emitted.join(format!("{class}.java")))
            .arg(emitted.join(format!("{sam}.java")))
            .arg(emitted.join("Runner.java"))
            .output()
            .unwrap();
        assert!(
            compile.status.success(),
            "{class}: javac rejected the recovered text:\n{}\n{}",
            recovered.text,
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = Command::new("java")
            .args(["-Xverify:all", "-classpath"])
            .arg(&emitted)
            .arg("Runner")
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{class}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            expected,
            "{class} recovered"
        );
    }
}

/// A third site, an arm that is not one direct return, or a site inside a nested call keeps
/// the whole group: no site is projected and the helper stays a declared method. The direct
/// `invokestatic`/`ldc` census refusal is covered by the library's use-census tests.
#[test]
fn a_shared_array_helper_group_with_one_unprojectable_site_keeps_every_site_and_the_helper() {
    let scratch = Scratch::new();
    for (label, class, choose) in [
        (
            "three sites",
            "ChainThree",
            "if (f) return int[]::new; else if (!f) return int[]::new; else return int[]::new;",
        ),
        (
            "assignment arm",
            "AssignArm",
            "if (f) return int[]::new; else { ArrayMaker g = int[]::new; return g; }",
        ),
        (
            "nested expression",
            "NestedArm",
            "if (f) return int[]::new; else return identity(int[]::new);",
        ),
    ] {
        let original = scratch.child(class);
        fs::write(
            original.join(format!("{class}.java")),
            format!(
                "public class {class} {{\n  static ArrayMaker identity(ArrayMaker m) {{ return m; }}\n  public static ArrayMaker choose(boolean f) {{ {choose} }}\n}}\n"
            ),
        )
        .unwrap();
        fs::write(
            original.join("ArrayMaker.java"),
            "public interface ArrayMaker { int[] make(Integer n); }\n",
        )
        .unwrap();
        let compile = Command::new("javac")
            .args(["--release", "8", "-g:none", "-d"])
            .arg(&original)
            .arg(original.join(format!("{class}.java")))
            .arg(original.join("ArrayMaker.java"))
            .output()
            .unwrap();
        assert!(
            compile.status.success(),
            "{label}: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let bytes = fs::read(original.join(format!("{class}.class"))).unwrap();
        let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
        let helper = lambda_helper_name(&bytes, "choose");
        let snapshot = open_plain_jar_pair(class, &bytes, "ArrayMaker", &maker);
        let recovered = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
        assert!(
            !recovered.text.contains("::new")
                && !recovered.text.contains("omitted physical helper")
                && !recovered.text.contains("array-constructor site"),
            "{label}: one unprojectable site must keep the whole group:\n{}",
            recovered.text
        );
        let declared = format!("static int[] {helper}(");
        assert!(
            recovered
                .text
                .lines()
                .any(|line| !line.trim_start().starts_with("//") && line.contains(&declared)),
            "{label}: the helper stays a declared method:\n{}",
            recovered.text
        );
        let choose = body(&recovered, "choose");
        assert!(
            choose.text.matches(&helper).count() >= 2,
            "{label}: every lambda call stays:\n{}",
            choose.text
        );
    }
}

#[test]
fn two_site_array_constructor_projection_budget_stop_keeps_both_sites_and_the_helper() {
    let scratch = Scratch::new();
    let original = scratch.child("array-maker-budget-original");
    let (bytes, maker) = compile_shared_array_helper(
        &original,
        "BoxedMulti",
        "choose",
        "if (f) return int[]::new; else return int[]::new;",
        "ArrayMaker",
        "int",
    );
    let snapshot = open_plain_jar_pair("BoxedMulti", &bytes, "ArrayMaker", &maker);
    let complete = closed_class_source(&snapshot, "BoxedMulti", &RecoveryEvidenceRequest::all());
    assert!(complete.text.contains("int[]::new"), "{}", complete.text);
    // The first IrItems cut that refuses the projection must refuse it whole: no arm is
    // rewritten, no marker is written and the helper stays declared.
    let mut stopped = None;
    for cut in 1..=complete.usage.ir_items {
        let mut limits = complete.limits.clone();
        limits.ir_items = complete.usage.ir_items.saturating_sub(cut);
        let mut request = request(&snapshot, "BoxedMulti");
        request.environment.policy = EnvironmentPolicy::PlainJar;
        let OperationOutcome::Performed(report) = Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snapshot),
                &request,
                &RecoveryEvidenceRequest::all(),
                &mut Budget::new(limits),
            )
            .unwrap()
        else {
            panic!("the stopped request keeps its report");
        };
        if !report.text.contains("::new") {
            stopped = Some(report);
            break;
        }
    }
    let report = stopped.expect("some IrItems cut stops the projection");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "budget_exceeded_ir_items"),
        "the refusal is the IrItems stop: {:?}",
        report.diagnostics
    );
    assert!(
        !report.text.contains("array-constructor site")
            && !report.text.contains("omitted physical helper"),
        "{}",
        report.text
    );
    let choose = body(&report, "choose");
    assert!(
        choose.text.matches("lambda$choose$0").count() == 2 && choose.text.contains("} else {"),
        "{}",
        choose.text
    );
}
/// One Java 8 compile leg: the default `javac --release 8`, or a native JDK 8 under `home`.
struct Jdk8 {
    label: &'static str,
    home: Option<PathBuf>,
}

impl Jdk8 {
    fn modern() -> Self {
        Self {
            label: "modern",
            home: None,
        }
    }

    /// An explicitly configured JDK 8, or macOS's standard discovery when available.
    fn native() -> Option<Self> {
        let home = if let Some(home) = std::env::var_os("JAVA8_HOME") {
            let home = PathBuf::from(home);
            assert!(
                home.join("bin/javac").is_file() && home.join("bin/java").is_file(),
                "JAVA8_HOME must name a JDK 8 with bin/javac and bin/java: {}",
                home.display()
            );
            home
        } else {
            let output = Command::new("/usr/libexec/java_home")
                .args(["-v", "1.8"])
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            PathBuf::from(String::from_utf8(output.stdout).ok()?.trim())
        };
        assert!(
            home.join("bin/javac").is_file() && home.join("bin/java").is_file(),
            "native Java 8 discovery did not return a JDK with bin/javac and bin/java: {}",
            home.display()
        );
        Some(Self {
            label: "native",
            home: Some(home),
        })
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.home
            .as_ref()
            .map_or_else(|| PathBuf::from(name), |home| home.join("bin").join(name))
    }

    fn compile(&self, directory: &Path, classpath: Option<&Path>, sources: &[PathBuf]) {
        let mut command = Command::new(self.tool("javac"));
        match &self.home {
            None => command.args(["--release", "8", "-g:none", "-Xlint:-options"]),
            Some(_) => command.args(["-g:none", "-source", "8", "-target", "8", "-Xlint:-options"]),
        };
        if let Some(classpath) = classpath {
            command.arg("-classpath").arg(classpath);
        }
        let output = command
            .arg("-d")
            .arg(directory)
            .args(sources)
            .output()
            .expect("a JDK 8 javac is available");
        assert!(
            output.status.success(),
            "{} javac rejected {}:\n{}",
            self.label,
            directory.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn run(&self, classpath: &Path, main: &str) -> String {
        let output = Command::new(self.tool("java"))
            .args(["-Xverify:all", "-classpath"])
            .arg(classpath)
            .arg(main)
            .output()
            .expect("a JDK 8 java is available");
        assert!(
            output.status.success(),
            "{} java failed {}:\n{}",
            self.label,
            main,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("the run's output is UTF-8")
    }
}

/// The class source without its `//` comment lines: what javac reads.
fn plain_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(str::trim)
        .collect()
}

#[test]
fn local_declaration_initializer_of_one_array_helper_projects_in_place_and_executes() {
    let scratch = Scratch::new();
    // Renamed class/method/parameter, different prints, another element type and one more
    // statement before the declaration (the site moves from BCI 8 to 16) are the same proof.
    // (class, method, parameter, SAM, javac element, recovered array type, statements before the
    // declaration, statements after it, expected output, site BCI)
    for (class, method, parameter, sam, element, array_type, before, after, expected, site) in [
        (
            "DirectAssignment",
            "length",
            "Integer",
            "ArrayMaker",
            "int",
            "int",
            &["System.out.print(\"before|\");"][..],
            &["System.out.print(\"after|\");"][..],
            "before|after|5\nbefore|after|java.lang.NegativeArraySizeException\nbefore|after|java.lang.NullPointerException\n",
            8,
        ),
        (
            "LocalInit",
            "count",
            "java.lang.Integer",
            "TextMaker",
            "String",
            "java.lang.String",
            &["System.out.print(\"enter>\");"][..],
            &["System.out.print(\"<leave\");", "System.out.print(\"|\");"][..],
            "enter><leave|5\nenter><leave|java.lang.NegativeArraySizeException\nenter><leave|java.lang.NullPointerException\n",
            8,
        ),
        (
            "ShiftedInit",
            "size",
            "Integer",
            "ArrayMaker",
            "int",
            "int",
            &["System.out.print(\"one|\");", "System.out.print(\"two|\");"][..],
            &["System.out.print(\"three|\");"][..],
            "one|two|three|5\none|two|three|java.lang.NegativeArraySizeException\none|two|three|java.lang.NullPointerException\n",
            16,
        ),
    ] {
        let mut legs = vec![Jdk8::modern()];
        legs.extend(Jdk8::native());
        assert_eq!(legs[0].label, "modern", "modern --release 8 is mandatory");
        for jdk in &legs {
            let label = format!("{class}/{}", jdk.label);
            let original = scratch.child(&format!("{class}-{}-original", jdk.label));
            let mut statements: Vec<String> = before
                .iter()
                .chain(after)
                .map(|statement| format!("        {statement};\n"))
                .collect();
            let declaration = format!("        {sam} saved = {element}[]::new;\n");
            statements.insert(before.len(), declaration.clone());
            fs::write(
                original.join(format!("{sam}.java")),
                format!("public interface {sam} {{ {element}[] make(Integer n); }}\n"),
            )
            .unwrap();
            fs::write(
                original.join(format!("{class}.java")),
                format!(
                    "public class {class} {{\n    public static int {method}({parameter} size) {{\n{}\n        return saved.make(size).length;\n    }}\n}}\n",
                    statements.concat(),
                ),
            )
            .unwrap();
            jdk.compile(
                &original,
                None,
                &[
                    original.join(format!("{sam}.java")),
                    original.join(format!("{class}.java")),
                ],
            );
            let bytes = fs::read(original.join(format!("{class}.class"))).unwrap();
            let maker = fs::read(original.join(format!("{sam}.class"))).unwrap();
            let (helper, helper_descriptor) = lambda_helper_declaration(&bytes, method);
            // An open scope keeps the physical helper beside the ordinary inline lambda.
            let open_scope = class_source(&open(&bytes), class, &RecoveryEvidenceRequest::all());
            assert!(
                !open_scope.text.contains("::new") && open_scope.text.contains(&helper),
                "{label}: an open scope keeps the physical helper:\n{}",
                open_scope.text
            );
            let snapshot = open_plain_jar_pair(class, &bytes, sam, &maker);
            let recovered = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
            assert!(
                recovered
                    .diagnostics
                    .iter()
                    .all(|diagnostic| diagnostic.severity != model::DiagnosticSeverity::Error),
                "{label}: {:?}",
                recovered.diagnostics
            );
            // Only the initialiser changes: the declaration keeps its position between the
            // surrounding effects, and the method's own `int` return is untouched.
            let lines = plain_lines(&recovered.text);
            let at = lines
                .iter()
                .position(|line| line.ends_with(&format!("= {array_type}[]::new;")))
                .unwrap_or_else(|| {
                    panic!("{label}: no projected declaration:\n{}", recovered.text)
                });
            assert_eq!(
                lines[at],
                format!("{sam} local1 = {array_type}[]::new;"),
                "{label}"
            );
            let spelled = |statements: &[&str]| -> Vec<String> {
                statements
                    .iter()
                    .map(|statement| statement.replace("System.out", "java.lang.System.out"))
                    .collect()
            };
            let mut window = spelled(before);
            window.push(lines[at].to_owned());
            window.extend(spelled(after));
            assert_eq!(
                &lines[at - before.len()..=at + after.len()],
                window.as_slice(),
                "{label}: only the initialiser changes; every effect stays in order"
            );
            assert_eq!(
                recovered.text.matches("::new").count(),
                1,
                "{label}: exactly one site:\n{}",
                recovered.text
            );
            assert!(
                !recovered.text.contains("->") && !recovered.text.contains(&helper),
                "{label}: the helper and the lambda call leave the class source:\n{}",
                recovered.text
            );
            assert!(
                recovered.text.contains(&format!(
                    "projected 1 array-constructor site(s) at [{site}] from exact helper"
                )) && recovered.text.contains("omitted physical helper"),
                "{label}:\n{}",
                recovered.text
            );
            // The method-level report and the physical method table keep the ordinary lambda and
            // the helper; the site's own record names the real `invokedynamic` BCI and CP entry.
            // The assembled class text publishes no instruction-level map of its own.
            let method_report = body(&recovered, method);
            assert!(
                !method_report.text.contains("::new") && method_report.text.contains(&helper),
                "{label}: the method report keeps the ordinary lambda text:\n{}",
                method_report.text
            );
            assert_eq!(method_report.lambdas.len(), 1, "{label}");
            assert_eq!(
                method_report.lambdas[0].use_site, site,
                "{label}: the lambda record is anchored at the physical BCI"
            );
            assert!(
                method_report.lambdas[0].site_cp > 0,
                "{label}: the physical invokedynamic retains its decoded constant-pool index"
            );
            let physical = recovered
                .methods
                .iter()
                .find(|member| member.item.name.raw().0 == helper.as_bytes())
                .unwrap_or_else(|| panic!("{label}: the physical helper stays in the report"));
            let array_descriptor = if array_type == "int" {
                "[I".to_owned()
            } else {
                format!("[L{};", array_type.replace('.', "/"))
            };
            assert_eq!(
                physical.item.descriptor.raw().0,
                helper_descriptor.as_bytes(),
                "{label}"
            );
            assert!(
                matches!(
                    helper_descriptor.strip_suffix(&array_descriptor),
                    Some("(I)" | "(Ljava/lang/Integer;)")
                ),
                "{label}: {helper_descriptor} must take an int or Integer and return {array_descriptor}"
            );
            assert!(physical.text.contains(&helper), "{label}");
            // The JSON report carries the assembled class text and the physical method table:
            // the helper stays a reported member beside the projected text.
            let json = serde_json::to_string(&recovered).unwrap();
            assert!(
                json.contains(&helper) && json.contains(&helper_descriptor),
                "{label}: the JSON report keeps the physical helper"
            );
            // Both executions: the original bytecode and the complete recovered text, recompiled
            // as Java 8 exactly as written (markers are comments).
            let runner = |class: &str, method: &str| {
                format!(
                    "public class Runner {{ public static void main(String[] args) {{\n\
                     \x20   for (Integer n : new Integer[]{{5, -1, null}}) {{\n\
                     \x20       try {{ System.out.println({class}.{method}(n)); }} catch (RuntimeException failure) {{ System.out.println(failure.getClass().getName()); }}\n\
                     \x20   }}\n\
                     }}}}\n"
                )
            };
            let original_run = scratch.child(&format!("{class}-{}-run-original", jdk.label));
            for file in [format!("{class}.class"), format!("{sam}.class")] {
                fs::copy(original.join(&file), original_run.join(&file)).unwrap();
            }
            fs::write(original_run.join("Runner.java"), runner(class, method)).unwrap();
            jdk.compile(
                &original_run,
                Some(&original_run),
                &[original_run.join("Runner.java")],
            );
            assert_eq!(
                jdk.run(&original_run, "Runner"),
                expected,
                "{label} original"
            );
            let emitted = scratch.child(&format!("{class}-{}-emitted", jdk.label));
            fs::write(emitted.join(format!("{class}.java")), &recovered.text).unwrap();
            fs::copy(
                original.join(format!("{sam}.java")),
                emitted.join(format!("{sam}.java")),
            )
            .unwrap();
            fs::write(emitted.join("Runner.java"), runner(class, method)).unwrap();
            jdk.compile(
                &emitted,
                None,
                &[
                    emitted.join(format!("{class}.java")),
                    emitted.join(format!("{sam}.java")),
                    emitted.join("Runner.java"),
                ],
            );
            assert_eq!(jdk.run(&emitted, "Runner"), expected, "{label} recovered");
        }
    }
}

#[test]
fn local_declaration_array_constructor_projection_budget_stop_keeps_lambda_and_helper() {
    let scratch = Scratch::new();
    let jdk = Jdk8::modern();
    let original = scratch.child("local-initializer-budget-original");
    fs::write(
        original.join("ArrayMaker.java"),
        "public interface ArrayMaker { int[] make(Integer n); }\n",
    )
    .unwrap();
    fs::write(
        original.join("DirectAssignment.java"),
        "public class DirectAssignment {\n\
         \x20   public static int length(Integer size) {\n\
         \x20       System.out.print(\"before|\");\n\
         \x20       ArrayMaker saved = int[]::new;\n\
         \x20       System.out.print(\"after|\");\n\
         \x20       return saved.make(size).length;\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    jdk.compile(
        &original,
        None,
        &[
            original.join("ArrayMaker.java"),
            original.join("DirectAssignment.java"),
        ],
    );
    let bytes = fs::read(original.join("DirectAssignment.class")).unwrap();
    let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
    let snapshot = open_plain_jar_pair("DirectAssignment", &bytes, "ArrayMaker", &maker);
    let complete = closed_class_source(
        &snapshot,
        "DirectAssignment",
        &RecoveryEvidenceRequest::all(),
    );
    assert!(complete.text.contains("int[]::new"), "{}", complete.text);
    // The first IrItems cut that refuses the projection must refuse it whole: the declaration
    // keeps the ordinary lambda, no marker is written and the helper is not omitted.
    let mut stopped = None;
    for cut in 1..=complete.usage.ir_items {
        let mut limits = complete.limits.clone();
        limits.ir_items = complete.usage.ir_items.saturating_sub(cut);
        let mut request = request(&snapshot, "DirectAssignment");
        request.environment.policy = EnvironmentPolicy::PlainJar;
        let OperationOutcome::Performed(report) = Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snapshot),
                &request,
                &RecoveryEvidenceRequest::all(),
                &mut Budget::new(limits),
            )
            .unwrap()
        else {
            panic!("the stopped request keeps its report");
        };
        if !report.text.contains("::new") {
            stopped = Some(report);
            break;
        }
    }
    let report = stopped.expect("some IrItems cut stops the projection");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "budget_exceeded_ir_items"),
        "the refusal is the IrItems stop: {:?}",
        report.diagnostics
    );
    assert!(
        !report.text.contains("array-constructor site")
            && !report.text.contains("omitted physical helper"),
        "{}",
        report.text
    );
    let length = body(&report, "length");
    assert!(
        length.text.contains("lambda$length$0") && !length.text.contains("::new"),
        "{}",
        length.text
    );
}

/// A later top-level write of a declared local: the site's lambda is the whole value of the
/// assignment, the declaration before it keeps its own initialiser, and every effect stays in
/// order. Renamed class/method/parameters, other prints and a `String[]` site are the same proof.
#[test]
fn later_top_level_assignment_of_one_array_helper_projects_in_place_and_executes() {
    let scratch = Scratch::new();
    // (class, SAM, recovered array type, statements between the declaration and the write,
    // statements after the write, expected output per input, site BCI)
    let subjects = [
        (
            "RenamedLater",
            "ArrayMaker",
            "int",
            &["System.out.print(\"assign|\");"][..],
            &["System.out.print(\"use|\");"][..],
            "seed|assign|use|7\nseed|assign|use|0\nseed|assign|use|java.lang.NegativeArraySizeException\nseed|assign|use|java.lang.NegativeArraySizeException\nseed|assign|use|java.lang.NullPointerException\n",
            13,
        ),
        (
            "TextLater",
            "TextMaker",
            "java.lang.String",
            &["System.out.print(\"three|\");"][..],
            &["System.out.print(\"four|\");"][..],
            "one|two|three|four|7\none|two|three|four|0\none|two|three|four|java.lang.NegativeArraySizeException\none|two|three|four|java.lang.NegativeArraySizeException\none|two|three|four|java.lang.NullPointerException\n",
            26,
        ),
        // The tail call of the same class reads the written local: the write is not its argument.
        (
            "CallLater",
            "ArrayMaker",
            "int",
            &[][..],
            &[][..],
            "call|7\ncall|0\ncall|java.lang.NegativeArraySizeException\ncall|java.lang.NegativeArraySizeException\ncall|java.lang.NullPointerException\n",
            2,
        ),
    ];
    for jdk in std::iter::once(Jdk8::modern()).chain(Jdk8::native()) {
        let label = jdk.label;
        let original = scratch.child(&format!("later-{label}-original"));
        let maker = original.join("ArrayMaker.java");
        fs::write(
            &maker,
            "public interface ArrayMaker { int[] make(Integer n); }\n",
        )
        .unwrap();
        fs::write(
            original.join("TextMaker.java"),
            "public interface TextMaker { String[] make(Integer n); }\n",
        )
        .unwrap();
        fs::write(
            original.join("RenamedLater.java"),
            "public class RenamedLater {\n\
             \x20   static ArrayMaker origin(ArrayMaker maker) { System.out.print(\"seed|\"); return maker; }\n\
             \x20   public static int tally(ArrayMaker prior, Integer count) {\n\
             \x20       ArrayMaker kept = origin(prior);\n\
             \x20       System.out.print(\"assign|\");\n\
             \x20       kept = int[]::new;\n\
             \x20       System.out.print(\"use|\");\n\
             \x20       return kept.make(count).length;\n\
             \x20   }\n\
             }\n",
        )
        .unwrap();
        fs::write(
            original.join("TextLater.java"),
            "public class TextLater {\n\
             \x20   public static int tally(Integer count) {\n\
             \x20       System.out.print(\"one|\");\n\
             \x20       System.out.print(\"two|\");\n\
             \x20       TextMaker kept = null;\n\
             \x20       System.out.print(\"three|\");\n\
             \x20       kept = java.lang.String[]::new;\n\
             \x20       System.out.print(\"four|\");\n\
             \x20       return kept.make(count).length;\n\
             \x20   }\n\
             }\n",
        )
        .unwrap();
        fs::write(
            original.join("CallLater.java"),
            "public class CallLater {\n\
             \x20   static int consume(ArrayMaker maker, Integer n) { System.out.print(\"call|\"); return maker.make(n).length; }\n\
             \x20   public static int tally(Integer count) {\n\
             \x20       ArrayMaker kept = null;\n\
             \x20       kept = int[]::new;\n\
             \x20       return consume(kept, count);\n\
             \x20   }\n\
             }\n",
        )
        .unwrap();
        let sources = [
            maker.clone(),
            original.join("TextMaker.java"),
            original.join("RenamedLater.java"),
            original.join("TextLater.java"),
            original.join("CallLater.java"),
        ];
        jdk.compile(&original, None, &sources);
        let array_maker = fs::read(original.join("ArrayMaker.class")).unwrap();
        let text_maker = fs::read(original.join("TextMaker.class")).unwrap();
        for (class, sam, array_type, between, after, expected, site) in subjects {
            let label = format!("{class}/{}", jdk.label);
            let bytes = fs::read(original.join(format!("{class}.class"))).unwrap();
            let (sam_bytes, companion) = if sam == "ArrayMaker" {
                (&array_maker, "ArrayMaker")
            } else {
                (&text_maker, "TextMaker")
            };
            let (helper, helper_descriptor) = lambda_helper_declaration(&bytes, "tally");
            // An open scope keeps the physical helper beside the ordinary inline lambda.
            let open_scope = class_source(&open(&bytes), class, &RecoveryEvidenceRequest::all());
            assert!(
                !open_scope.text.contains("::new") && open_scope.text.contains(&helper),
                "{label}: an open scope keeps the physical helper:\n{}",
                open_scope.text
            );
            let snapshot = plain_jar_classes(&[(class, &bytes), (companion, sam_bytes)]);
            let recovered = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
            let lines = plain_lines(&recovered.text);
            // The first write and the later write stay two statements: the declaration keeps
            // its own initialiser, the assignment alone takes the array reference, and every
            // effect stays in order around them.
            let at = lines
                .iter()
                .position(|line| line.ends_with(&format!("= {array_type}[]::new;")))
                .unwrap_or_else(|| panic!("{label}: no projected assignment:\n{}", recovered.text));
            let declared = lines[..at]
                .iter()
                .rposition(|line| line.starts_with(&format!("{sam} ")) && line.contains(" = "))
                .unwrap_or_else(|| {
                    panic!(
                        "{label}: the declaration stays before the write:\n{}",
                        recovered.text
                    )
                });
            let (declared_name, _) = lines[declared]
                .trim_start_matches(&format!("{sam} "))
                .split_once(" = ")
                .unwrap();
            assert_ne!(declared, at, "{label}: the write is not the declaration");
            assert_eq!(
                lines[at],
                format!("{declared_name} = {array_type}[]::new;"),
                "{label}"
            );
            assert_eq!(
                &lines[at - between.len()..at],
                between
                    .iter()
                    .map(|statement| statement.replace("System.out", "java.lang.System.out"))
                    .collect::<Vec<_>>()
                    .as_slice(),
                "{label}: the effects between the two writes stay in order"
            );
            assert_eq!(
                &lines[at + 1..=at + after.len()],
                after
                    .iter()
                    .map(|statement| statement.replace("System.out", "java.lang.System.out"))
                    .collect::<Vec<_>>()
                    .as_slice(),
                "{label}: the effects after the write stay in order"
            );
            assert_eq!(
                recovered.text.matches("::new").count(),
                1,
                "{label}:\n{}",
                recovered.text
            );
            assert!(
                !recovered.text.contains("->") && !recovered.text.contains(&helper),
                "{label}: the helper and the lambda call leave the class source:\n{}",
                recovered.text
            );
            assert!(
                recovered.text.contains(&format!(
                    "projected 1 array-constructor site(s) at [{site}] from exact helper"
                )) && recovered.text.contains("omitted physical helper"),
                "{label}:\n{}",
                recovered.text
            );
            // The method-level report and the physical table keep the ordinary lambda and the
            // helper beside the projected class text.
            let method_report = body(&recovered, "tally");
            assert!(
                !method_report.text.contains("::new") && method_report.text.contains(&helper),
                "{label}: the method report keeps the ordinary lambda text:\n{}",
                method_report.text
            );
            assert_eq!(method_report.lambdas.len(), 1, "{label}");
            assert_eq!(method_report.lambdas[0].use_site, site, "{label}");
            assert!(method_report.lambdas[0].site_cp > 0, "{label}");
            let array_descriptor = if array_type == "int" {
                "[I".to_owned()
            } else {
                format!("[L{};", array_type.replace('.', "/"))
            };
            assert!(
                matches!(
                    helper_descriptor.strip_suffix(&array_descriptor),
                    Some("(I)" | "(Ljava/lang/Integer;)")
                ),
                "{label}: {helper_descriptor}"
            );
            let physical = recovered
                .methods
                .iter()
                .find(|member| member.item.name.raw().0 == helper.as_bytes())
                .unwrap_or_else(|| panic!("{label}: the physical helper stays in the report"));
            assert_eq!(
                physical.item.descriptor.raw().0,
                helper_descriptor.as_bytes(),
                "{label}"
            );
            assert!(physical.text.contains(&helper), "{label}");
            let json = serde_json::to_string(&recovered).unwrap();
            assert!(
                json.contains(&helper) && json.contains(&helper_descriptor),
                "{label}"
            );
            // Both executions: the original bytecode and the complete recovered text, recompiled
            // as Java 8 exactly as written.
            let runner = |stale: bool| {
                let call = if stale {
                    format!("{class}.tally(stale, n)")
                } else {
                    format!("{class}.tally(n)")
                };
                let stale_line = "        ArrayMaker stale = ignored -> { throw new AssertionError(\"stale local\"); };\n";
                format!(
                    "public class Runner {{ public static void main(String[] args) {{\n\
                     {stale_line}\x20   for (Integer n : new Integer[]{{7, 0, -1, Integer.MIN_VALUE, null}}) {{\n\
                     \x20       try {{ System.out.println({call}); }} catch (RuntimeException failure) {{ System.out.println(failure.getClass().getName()); }}\n\
                     \x20   }}\n\
                     }}}}\n"
                )
            };
            let original_run = scratch.child(&format!("{class}-{label}-run-original"));
            let files = [
                format!("{class}.class"),
                "ArrayMaker.class".into(),
                "TextMaker.class".into(),
            ];
            for file in files {
                fs::copy(original.join(&file), original_run.join(&file)).unwrap();
            }
            fs::write(
                original_run.join("Runner.java"),
                runner(class == "RenamedLater"),
            )
            .unwrap();
            jdk.compile(
                &original_run,
                Some(&original_run),
                &[original_run.join("Runner.java")],
            );
            assert_eq!(
                jdk.run(&original_run, "Runner"),
                expected,
                "{label} original"
            );
            let emitted = scratch.child(&format!("{class}-{label}-emitted"));
            fs::write(emitted.join(format!("{class}.java")), &recovered.text).unwrap();
            let mut projected = vec![emitted.join(format!("{class}.java"))];
            fs::copy(&maker, emitted.join("ArrayMaker.java")).unwrap();
            projected.push(emitted.join("ArrayMaker.java"));
            if class == "TextLater" {
                fs::copy(
                    original.join("TextMaker.java"),
                    emitted.join("TextMaker.java"),
                )
                .unwrap();
                projected.push(emitted.join("TextMaker.java"));
            }
            fs::write(emitted.join("Runner.java"), runner(class == "RenamedLater")).unwrap();
            projected.push(emitted.join("Runner.java"));
            jdk.compile(&emitted, Some(&emitted), &projected);
            assert_eq!(jdk.run(&emitted, "Runner"), expected, "{label} recovered");
        }
    }
}

/// The write binds to one physical variable: a slot an `int` held before the reference write, a
/// parameter no statement declares, and a write inside a branch each keep the ordinary lambda.
#[test]
fn later_assignment_requires_one_physical_variable_with_an_initialised_declaration() {
    let scratch = Scratch::new();
    let jdk = Jdk8::modern();
    let original = scratch.child("later-binding-original");
    fs::write(
        original.join("ArrayMaker.java"),
        "public interface ArrayMaker { int[] make(Integer n); }\n",
    )
    .unwrap();
    fs::write(
        original.join("SlotReuse.java"),
        "public class SlotReuse {\n\
         \x20   public static int block(Integer count) {\n\
         \x20       { int kept = 1; System.out.print(kept); }\n\
         \x20       ArrayMaker kept;\n\
         \x20       kept = int[]::new;\n\
         \x20       return kept.make(count).length;\n\
         \x20   }\n\
         \x20   public static int parameter(ArrayMaker kept, Integer count) {\n\
         \x20       kept = int[]::new;\n\
         \x20       return kept.make(count).length;\n\
         \x20   }\n\
         \x20   public static int nested(Integer count) {\n\
         \x20       ArrayMaker kept = null;\n\
         \x20       if (count != null) { kept = int[]::new; }\n\
         \x20       return kept.make(count).length;\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    jdk.compile(
        &original,
        None,
        &[
            original.join("ArrayMaker.java"),
            original.join("SlotReuse.java"),
        ],
    );
    let bytes = fs::read(original.join("SlotReuse.class")).unwrap();
    let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
    // `block` reuses slot 1: the `int` write and the reference write are two physical variables
    // the reuse plan splits; the lambda's write is the second one's, which no initialiser declared.
    let javap = Command::new(jdk.tool("javap"))
        .args(["-c", "-p"])
        .arg(original.join("SlotReuse.class"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&javap.stdout);
    let block = text.split("public static int block(").nth(1).unwrap();
    assert!(
        block.contains("istore_1") && block.contains("astore_1"),
        "the fixture reuses slot 1:\n{text}"
    );
    let snapshot = plain_jar_classes(&[("SlotReuse", &bytes), ("ArrayMaker", &maker)]);
    let recovered = closed_class_source(&snapshot, "SlotReuse", &RecoveryEvidenceRequest::all());
    assert!(
        !recovered.text.contains("::new") && !recovered.text.contains("array-constructor site"),
        "{}",
        recovered.text
    );
    let plain = plain_lines(&recovered.text).join("\n");
    for method in ["block", "parameter", "nested"] {
        let report = body(&recovered, method);
        assert!(
            report.text.contains(" -> ") && report.text.contains("lambda$"),
            "`{method}` keeps its ordinary lambda:\n{}",
            report.text
        );
    }
    // Two spellings for the two variables of slot 1: the int's declaration and the lambda's
    // assignment name different locals.
    let block_lines: Vec<&str> = plain
        .split("public static int block(")
        .nth(1)
        .unwrap()
        .lines()
        .take(6)
        .collect();
    let declared = block_lines
        .iter()
        .find(|line| line.starts_with("int ") && line.contains(" = 1;"))
        .unwrap_or_else(|| panic!("{plain}"));
    let written = block_lines
        .iter()
        .find(|line| line.contains(" -> "))
        .unwrap_or_else(|| panic!("{plain}"));
    let int_name = declared
        .trim_start_matches("int ")
        .split(' ')
        .next()
        .unwrap();
    assert!(
        !written.starts_with(&format!("{int_name} = ")),
        "the write names the reference variable, not the int:\n{plain}"
    );
}

/// An IrItems cut inside the later-write projection refuses it whole: the assignment keeps the
/// ordinary lambda, no marker is written and the helper is not omitted.
#[test]
fn later_assignment_array_constructor_projection_budget_stop_keeps_lambda_and_helper() {
    let scratch = Scratch::new();
    let jdk = Jdk8::modern();
    let original = scratch.child("later-budget-original");
    fs::write(
        original.join("ArrayMaker.java"),
        "public interface ArrayMaker { int[] make(Integer n); }\n",
    )
    .unwrap();
    fs::write(
        original.join("BudgetLater.java"),
        "public class BudgetLater {\n\
         \x20   public static int tally(Integer count) {\n\
         \x20       System.out.print(\"before|\");\n\
         \x20       ArrayMaker kept = null;\n\
         \x20       kept = int[]::new;\n\
         \x20       System.out.print(\"after|\");\n\
         \x20       return kept.make(count).length;\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    jdk.compile(
        &original,
        None,
        &[
            original.join("ArrayMaker.java"),
            original.join("BudgetLater.java"),
        ],
    );
    let bytes = fs::read(original.join("BudgetLater.class")).unwrap();
    let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
    let snapshot = plain_jar_classes(&[("BudgetLater", &bytes), ("ArrayMaker", &maker)]);
    let complete = closed_class_source(&snapshot, "BudgetLater", &RecoveryEvidenceRequest::all());
    assert!(complete.text.contains("int[]::new"), "{}", complete.text);
    // The first IrItems cut that refuses the projection must refuse it whole: the assignment
    // keeps the ordinary lambda, no marker is written and the helper is not omitted.
    let mut request = request(&snapshot, "BudgetLater");
    request.environment.policy = EnvironmentPolicy::PlainJar;
    let mut stopped = None;
    for cut in 1..=complete.usage.ir_items {
        let mut limits = complete.limits.clone();
        limits.ir_items = complete.usage.ir_items.saturating_sub(cut);
        let OperationOutcome::Performed(report) = Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snapshot),
                &request,
                &RecoveryEvidenceRequest::all(),
                &mut Budget::new(limits),
            )
            .unwrap()
        else {
            panic!("the stopped request keeps its report");
        };
        if !report.text.contains("::new") {
            stopped = Some(report);
            break;
        }
    }
    let report = stopped.expect("some IrItems cut stops the projection");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "budget_exceeded_ir_items"),
        "the refusal is the IrItems stop: {:?}",
        report.diagnostics
    );
    assert!(
        !report.text.contains("array-constructor site")
            && !report.text.contains("omitted physical helper"),
        "{}",
        report.text
    );
    let tally = body(&report, "tally");
    assert!(
        tally.text.contains("lambda$tally$0") && !tally.text.contains("::new"),
        "{}",
        tally.text
    );
}

/// The acceptable declaration and return-call argument share a helper with unproved consumers
/// on modern javac. Native javac gives those sites independent physical helpers.
#[test]
fn shared_helper_keeps_an_acceptable_declaration_beside_unproved_consumers() {
    let scratch = Scratch::new();
    let mut legs = vec![Jdk8::modern()];
    legs.extend(Jdk8::native());
    assert_eq!(legs[0].label, "modern", "modern --release 8 is mandatory");
    // The physical report still describes every ordinary lambda, including `nested`.
    let consumers = [
        ("nested", "argument of a call"),
        ("object", "assignment to a declared `Object` local"),
        // Acceptable on its own (2.3d.2b), and kept because the shared helper has the others.
        ("declared", "a later write bound to its declaration"),
        ("both", "declaration and `return` in one method"),
        ("nestedDecl", "nested inside a declaration's initialiser"),
        ("<clinit>", "field initialiser"),
    ];
    for jdk in &legs {
        let shared = jdk.home.is_none();
        let original = scratch.child(&format!("mixed-{}-original", jdk.label));
        fs::write(
            original.join("ArrayMaker.java"),
            "public interface ArrayMaker { int[] make(Integer n); }\n",
        )
        .unwrap();
        fs::write(
            original.join("MixedProbe.java"),
            "public class MixedProbe {\n\
             \x20   public static int length(Integer n) {\n\
             \x20       ArrayMaker saved = int[]::new;\n\
             \x20       return saved.make(n).length;\n\
             \x20   }\n\
             \x20   public static ArrayMaker nested() { return pass(int[]::new); }\n\
             \x20   private static ArrayMaker pass(ArrayMaker value) { return value; }\n\
             \x20   public static Object object(boolean choose) {\n\
             \x20       Object saved;\n\
             \x20       if (choose) { saved = (ArrayMaker) int[]::new; } else { saved = \"word\"; }\n\
             \x20       return saved;\n\
             \x20   }\n\
             \x20   public static int declared(Integer n) {\n\
             \x20       ArrayMaker saved = null;\n\
             \x20       saved = int[]::new;\n\
             \x20       return saved.make(n).length;\n\
             \x20   }\n\
             \x20   public static ArrayMaker both(Integer n) {\n\
             \x20       ArrayMaker saved = int[]::new;\n\
             \x20       if (n == null) return saved;\n\
             \x20       return int[]::new;\n\
             \x20   }\n\
             \x20   public static int nestedDecl(Integer n) {\n\
             \x20       int size = pass(int[]::new).make(n).length;\n\
             \x20       return size;\n\
             \x20   }\n\
             \x20   public static ArrayMaker fieldHolder = int[]::new;\n\
             }\n",
        )
        .unwrap();
        jdk.compile(
            &original,
            None,
            &[
                original.join("ArrayMaker.java"),
                original.join("MixedProbe.java"),
            ],
        );
        let bytes = fs::read(original.join("MixedProbe.class")).unwrap();
        let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
        let (length_helper, descriptor) = lambda_helper_declaration(&bytes, "length");
        let snapshot = open_plain_jar_pair("MixedProbe", &bytes, "ArrayMaker", &maker);
        let recovered =
            closed_class_source(&snapshot, "MixedProbe", &RecoveryEvidenceRequest::all());
        let plain = plain_lines(&recovered.text).join("\n");
        // The physical identity of `length`'s helper is reported whatever the verdict.
        let physical = recovered
            .methods
            .iter()
            .find(|member| member.item.name.raw().0 == length_helper.as_bytes())
            .unwrap_or_else(|| panic!("{}: {length_helper} stays in the report", jdk.label));
        assert_eq!(physical.item.descriptor.raw().0, descriptor.as_bytes());
        let json = serde_json::to_string(&recovered).unwrap();
        assert!(json.contains(&length_helper), "{}", jdk.label);
        let length = body(&recovered, "length");
        assert_eq!(length.lambdas.len(), 1, "{}", jdk.label);
        assert_eq!(
            length.lambdas[0].use_site, 0,
            "{}: the site is anchored at its physical BCI",
            jdk.label
        );
        assert!(
            length.lambdas[0].site_cp > 0,
            "{}: the decoded invokedynamic retains its constant-pool index",
            jdk.label
        );
        for (method, consumer) in consumers {
            let report = body(&recovered, method);
            assert!(
                report.text.contains(" -> "),
                "{}: `{method}` ({consumer}) keeps its ordinary lambda:\n{}",
                jdk.label,
                report.text
            );
            assert!(
                shared || !report.text.contains("lambda$length$0"),
                "{}: `{method}` never touches `length`'s helper:\n{}",
                jdk.label,
                report.text
            );
        }
        if shared {
            // Every site shares `lambda$length$0`: one unproved consumer keeps the whole group,
            // including the acceptable declaration, and the helper stays a declared method.
            assert!(
                !recovered.text.contains("::new")
                    && !recovered.text.contains("omitted physical helper")
                    && !recovered.text.contains("array-constructor site"),
                "{}: the shared group is kept:\n{}",
                jdk.label,
                recovered.text
            );
            assert!(
                plain.contains(&format!("int[] {length_helper}(")),
                "{}: the helper stays declared:\n{plain}",
                jdk.label
            );
            assert!(
                length.text.contains(&length_helper),
                "{}: the acceptable declaration keeps its lambda call:\n{}",
                jdk.label,
                length.text
            );
        } else {
            // The two declaration sites and the direct argument of `pass` own separate helpers.
            assert!(
                plain.contains("ArrayMaker local1 = int[]::new;\nreturn local1"),
                "{}:\n{plain}",
                jdk.label
            );
            assert!(
                plain.contains("return pass((ArrayMaker) int[]::new);"),
                "{plain}"
            );
            assert_eq!(plain.matches("::new").count(), 4, "{}:\n{plain}", jdk.label);
            assert!(
                plain.contains("ArrayMaker local1 = null;\nlocal1 = int[]::new;\nreturn local1"),
                "{}: the later write projects beside its declaration:\n{plain}",
                jdk.label
            );
            assert!(
                plain.contains("int[]::new;\nif (arg0 == null) {\nreturn local1;\n} else {\nreturn (java.lang.Integer p0_) -> MixedProbe.lambda$both$5(p0_);"),
                "{}: `both` keeps its return-shaped site:\n{plain}",
                jdk.label
            );
            let nested_helper = lambda_helper_name(&bytes, "nested");
            for omitted in [length_helper.as_str(), &nested_helper, "lambda$both$4"] {
                assert!(
                    !plain.contains(&format!(" {omitted}(")),
                    "{}: {omitted} is omitted:\n{plain}",
                    jdk.label
                );
            }
            // `both`'s second helper stays a declared method beside its lambda; the remaining
            // single-use helpers are each an ordinary lambda channel case, inlined and omitted
            // on their own proof, never an array reference.
            assert!(
                plain.contains("int[] lambda$both$5(int")
                    && !plain.contains("lambda$nestedDecl$6(")
                    && !plain.contains("lambda$static$7("),
                "{}: the other helpers keep their own presentation:\n{plain}",
                jdk.label
            );
            assert!(
                recovered
                    .text
                    .matches("projected 1 array-constructor site(s) at [0]")
                    .count()
                    == 3
                    && !recovered.text.contains("site(s) at [12]"),
                "{}: both declarations and the direct argument project at their own sites:\n{}",
                jdk.label,
                recovered.text
            );
        }
    }
}

#[test]
fn final_static_call_array_argument_preserves_order_overload_and_physical_report() {
    let scratch = Scratch::new();
    for jdk in std::iter::once(Jdk8::modern()).chain(Jdk8::native()) {
        let original = scratch.child(&format!("argument-{}-original", jdk.label));
        let emitted = scratch.child(&format!("argument-{}-emitted", jdk.label));
        let subjects = [
            (
                "NestedArrayArgument",
                r#"
                private static int before() { System.out.println("before"); return 10; }
                private static int after() { System.out.println("after"); return 20; }
                private static int choose(int left, ArrayMaker maker, int right, Integer n) {
                    System.out.println("choose"); return left + right + maker.make(n).length;
                }
                public static int run(Integer n) {
                    System.out.println("run"); return choose(before(), int[]::new, after(), n);
                }"#,
                "return choose(before(), (ArrayMaker) int[]::new, after(), arg0);",
            ),
            (
                "OverloadedArrayArgument",
                r#"
                private static int choose(ArrayMaker maker, Integer n) { return maker.make(n).length; }
                private static int choose(IntMaker maker, Integer n) { return 100 + maker.make(n).length; }
                public static int run(Integer n) { return choose((ArrayMaker) int[]::new, n); }
                "#,
                "return choose((ArrayMaker) int[]::new, arg0);",
            ),
        ];
        let mut sources = Vec::new();
        for (name, source) in [
            (
                "ArrayMaker",
                "interface ArrayMaker { int[] make(Integer n); }",
            ),
            ("IntMaker", "interface IntMaker { int[] make(int n); }"),
            (
                "Runner",
                r#"public class Runner {
                public static void main(String[] args) {
                    for (Integer n : new Integer[] {5, null, -1, Integer.MIN_VALUE}) {
                        try { System.out.println(NestedArrayArgument.run(n)); }
                        catch (RuntimeException e) { System.out.println(e.getClass().getSimpleName()); }
                    }
                    System.out.println(OverloadedArrayArgument.run(5));
                }
            }"#,
            ),
        ] {
            let path = original.join(format!("{name}.java"));
            fs::write(&path, source).unwrap();
            sources.push(path);
        }
        for (name, members, _) in subjects {
            let path = original.join(format!("{name}.java"));
            fs::write(&path, format!("public class {name} {{ {members} }}")).unwrap();
            sources.push(path);
        }
        jdk.compile(&original, None, &sources);
        let original_output = jdk.run(&original, "Runner");
        let effects = "run\nbefore\nafter\nchoose\n";
        assert_eq!(
            original_output,
            format!(
                "{effects}35\n{effects}NullPointerException\n{effects}NegativeArraySizeException\n{effects}NegativeArraySizeException\n5\n"
            )
        );
        let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
        let int_maker = fs::read(original.join("IntMaker.class")).unwrap();
        let mut projected_sources = Vec::new();
        for (class, _, expected_call) in subjects {
            let bytes = fs::read(original.join(format!("{class}.class"))).unwrap();
            let (helper, descriptor) = lambda_helper_declaration(&bytes, "run");
            let snapshot = plain_jar_classes(&[
                (class, &bytes),
                ("ArrayMaker", &maker),
                ("IntMaker", &int_maker),
            ]);
            let recovered = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
            let physical = body(&recovered, "run");
            let [site] = physical.lambdas.as_slice() else {
                panic!("expected one physical site")
            };
            assert!(physical.text.contains(" -> ") && physical.text.contains(&helper));
            assert!(!physical.text.contains("::new") && site.site_cp > 0);
            assert!(
                recovered
                    .methods
                    .iter()
                    .any(|m| m.item.name.raw().0 == helper.as_bytes()
                        && m.item.descriptor.raw().0 == descriptor.as_bytes())
            );
            assert!(
                plain_lines(&recovered.text).contains(&expected_call),
                "{} {class}:\n{}",
                jdk.label,
                recovered.text
            );
            assert_eq!(recovered.text.matches("::new").count(), 1);
            assert!(recovered.text.contains(&format!(
                "projected 1 array-constructor site(s) at [{}]",
                site.use_site
            )));
            assert!(
                recovered.text.contains("omitted physical helper")
                    && !plain_lines(&recovered.text)
                        .iter()
                        .any(|line| line.contains(&helper))
            );
            let path = emitted.join(format!("{class}.java"));
            fs::write(&path, &recovered.text).unwrap();
            projected_sources.push(path);
            if class == "OverloadedArrayArgument" && jdk.home.is_none() {
                assert_array_argument_projection_budget_stop(&snapshot, class, &recovered, &helper);
            }
        }
        for name in ["ArrayMaker", "IntMaker", "Runner"] {
            let file = format!("{name}.class");
            fs::copy(original.join(&file), emitted.join(file)).unwrap();
        }
        jdk.compile(&emitted, Some(&emitted), &projected_sources);
        assert_eq!(
            jdk.run(&emitted, "Runner"),
            original_output,
            "{}",
            jdk.label
        );
    }
}

fn assert_array_argument_projection_budget_stop(
    snapshot: &ArtifactSnapshot,
    class: &str,
    complete: &ClassSourceReport,
    helper: &str,
) {
    let mut request = request(snapshot, class);
    request.environment.policy = EnvironmentPolicy::PlainJar;
    for cut in 1..=complete.usage.ir_items {
        let mut limits = complete.limits.clone();
        limits.ir_items = complete.usage.ir_items - cut;
        let OperationOutcome::Performed(report) = Engine::new()
            .class_source_with_evidence(
                slice::from_ref(snapshot),
                &request,
                &RecoveryEvidenceRequest::all(),
                &mut Budget::new(limits),
            )
            .unwrap()
        else {
            panic!("the stopped request keeps its report")
        };
        if report.text.contains("::new") {
            continue;
        }
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "budget_exceeded_ir_items")
        );
        assert!(
            !report.text.contains("array-constructor site")
                && !report.text.contains("omitted physical helper")
        );
        assert!(
            report.text.contains(&format!("int[] {helper}("))
                && body(&report, "run").text.contains(helper),
            "{}",
            report.text
        );
        return;
    }
    panic!("no IrItems cut stopped the array argument projection");
}

#[test]
fn array_argument_requires_direct_same_class_static_call_and_exact_parameter() {
    let scratch = Scratch::new();
    let jdk = Jdk8::modern();
    let original = scratch.child("other-argument-consumers");
    fs::write(
        original.join("ArrayMaker.java"),
        "interface ArrayMaker { int[] make(Integer n); }",
    )
    .unwrap();
    fs::write(
        original.join("Other.java"),
        "class Other { static ArrayMaker take(ArrayMaker f) { return f; } }",
    )
    .unwrap();
    let subjects = [
        (
            "InstanceArgument",
            "ArrayMaker take(ArrayMaker f) { return f; }",
            "return take(int[]::new);",
        ),
        ("OtherOwner", "", "return Other.take(int[]::new);"),
        (
            "NestedOperand",
            "static ArrayMaker take(ArrayMaker f) { return f; }",
            "return take(take(int[]::new));",
        ),
        (
            "OtherParameter",
            "static Object take(Object o) { return o; }",
            "return take((ArrayMaker) int[]::new);",
        ),
    ];
    let mut sources = vec![
        original.join("ArrayMaker.java"),
        original.join("Other.java"),
    ];
    for (class, members, body) in subjects {
        let path = original.join(format!("{class}.java"));
        fs::write(
            &path,
            format!("class {class} {{ {members} public Object run() {{ {body} }} }}"),
        )
        .unwrap();
        sources.push(path);
    }
    jdk.compile(&original, None, &sources);
    let maker = fs::read(original.join("ArrayMaker.class")).unwrap();
    let other = fs::read(original.join("Other.class")).unwrap();
    for (class, _, _) in subjects {
        let bytes = fs::read(original.join(format!("{class}.class"))).unwrap();
        let snapshot =
            plain_jar_classes(&[(class, &bytes), ("ArrayMaker", &maker), ("Other", &other)]);
        let report = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
        assert!(
            !report.text.contains("::new") && !report.text.contains("array-constructor site"),
            "{class}:\n{}",
            report.text
        );
        assert!(
            body(&report, "run").text.contains(" -> "),
            "{class}:\n{}",
            report.text
        );
    }
}

#[test]
fn captured_array_length_stays_a_lambda_call_and_keeps_its_physical_helper() {
    let scratch = Scratch::new();
    let original = scratch.child("captured-array-original");
    fs::write(
        original.join("CapturedArray.java"),
        "import java.util.function.Supplier;\n\
         public class CapturedArray {\n\
             static Supplier<int[]> array(int n) { return () -> new int[n]; }\n\
         }\n",
    )
    .expect("write the javac capture fixture");
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("CapturedArray.java"))
        .output()
        .expect("JDK javac is available for the captured-array regression");
    assert!(
        compile.status.success(),
        "javac rejected the original fixture:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let bytes = fs::read(original.join("CapturedArray.class"))
        .expect("javac writes the captured-array class");
    let snapshot = open(&bytes);
    let recovered = class_source(&snapshot, "CapturedArray", &RecoveryEvidenceRequest::all());
    let array = body(&recovered, "array");
    assert_eq!(array.lambdas.len(), 1, "{:?}", array.lambdas);
    assert_eq!(
        array.lambdas[0].form,
        Some(LambdaForm::Lambda),
        "the zero-argument SAM binds its array length at creation time"
    );
    assert!(
        array.text.contains("lambda$array$0"),
        "the physical helper call is retained:\n{}",
        array.text
    );
    assert!(
        !array.text.contains("int[]::new"),
        "a captured length cannot become a no-capture array constructor reference:\n{}",
        array.text
    );
    assert!(
        recovered.text.contains("lambda$array$0"),
        "the physical helper declaration remains in class-source:\n{}",
        recovered.text
    );

    let emitted = scratch.child("captured-array-emitted");
    fs::write(emitted.join("CapturedArray.java"), &recovered.text)
        .expect("write the reconstructed class source");
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("CapturedArray.java"))
        .output()
        .expect("JDK javac is available for reconstructed-source validation");
    assert!(
        recompile.status.success(),
        "javac rejected the captured-array recovery:\n{}\n{}",
        recovered.text,
        String::from_utf8_lossy(&recompile.stderr)
    );
}

#[test]
fn receiver_cast_output_and_ir_budgets_and_cancellation_do_not_publish_partial_java() {
    let snapshot = open(DIRECT_METHOD);
    let identity = method_identity(&snapshot, b"abs", b"(I)I");
    let evidence = RecoveryEvidenceRequest::essential();
    let complete = match recover_method(
        &snapshot,
        jarde::SourceTarget::JAVA_8,
        &identity,
        &evidence,
        &mut budget(),
    ) {
        OperationOutcome::Performed(report) => report,
        other => panic!("the immediate method-reference body completes: {other:?}"),
    };
    let recovery = complete.recovered.recovery();
    assert!(recovery.produced());
    assert!(
        recovery
            .text
            .contains("java.util.function.IntUnaryOperator")
    );
    assert!(complete.usage.output_bytes > 0);
    assert!(complete.usage.ir_items > 0);

    let mut output_limits = complete.limits.clone();
    output_limits.output_bytes = complete
        .usage
        .output_bytes
        .checked_sub(1)
        .expect("the complete body writes output");
    let output_stopped = recover_method(
        &snapshot,
        jarde::SourceTarget::JAVA_8,
        &identity,
        &evidence,
        &mut Budget::new(output_limits),
    );
    assert_no_partial_java_body(output_stopped, "one byte below the measured receiver body");

    let mut ir_limits = complete.limits.clone();
    ir_limits.ir_items = complete
        .usage
        .ir_items
        .checked_sub(1)
        .expect("the complete body charges IR items");
    let ir_stopped = recover_method(
        &snapshot,
        jarde::SourceTarget::JAVA_8,
        &identity,
        &evidence,
        &mut Budget::new(ir_limits),
    );
    assert_no_partial_java_body(ir_stopped, "one IR item below the complete receiver body");

    let token = jarde::budget::CancellationToken::new();
    token.cancel();
    let cancelled = recover_method(
        &snapshot,
        jarde::SourceTarget::JAVA_8,
        &identity,
        &evidence,
        &mut Budget::with_cancellation_token(complete.limits, token),
    );
    assert_no_partial_java_body(cancelled, "a pre-cancelled receiver body");
}

#[test]
fn no_capture_primitive_lambda_helpers_inline_as_one_class_projection() {
    let scratch = Scratch::new();
    let original = scratch.child("lambda-helper-original");
    fs::write(original.join("LambdaSubject.java"), "import java.util.function.*;\npublic final class LambdaSubject {\n  static IntSupplier zero() { return () -> 7; }\n  static IntUnaryOperator one() { return x -> x + 10; }\n  static IntBinaryOperator two() { return (x,y) -> x * 10 + y; }\n  static int run() { return zero().getAsInt() + one().applyAsInt(5) + two().applyAsInt(4,2); }\n}\n").unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("LambdaSubject.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join("LambdaSubject.class")).unwrap();
    let helpers = [
        lambda_helper_name(&bytes, "zero"),
        lambda_helper_name(&bytes, "one"),
        lambda_helper_name(&bytes, "two"),
    ];
    let snapshot = open_plain_jar("LambdaSubject", &bytes);
    let recovered =
        closed_class_source(&snapshot, "LambdaSubject", &RecoveryEvidenceRequest::all());
    for helper in &helpers {
        assert!(
            !recovered.text.contains(&format!("{}(", helper)),
            "helper call or declaration leaked: {}",
            recovered.text
        );
        assert!(
            recovered
                .methods
                .iter()
                .any(|method| method.item.name.raw().0 == helper.as_bytes()),
            "physical method report must remain for {helper}"
        );
    }
    assert!(recovered.text.contains("return () -> 7;"));
    assert!(recovered.text.contains("return (int arg0) -> arg0 + 10;"));
    assert!(
        recovered
            .text
            .contains("return (int arg0, int arg1) -> arg0 * 10 + arg1;")
    );
    let emitted = scratch.child("lambda-helper-emitted");
    fs::write(emitted.join("LambdaSubject.java"), &recovered.text).unwrap();
    fs::write(emitted.join("LambdaRunner.java"), "public class LambdaRunner { public static void main(String[] a) { System.out.println(LambdaSubject.run()); } }\n").unwrap();
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("LambdaSubject.java"))
        .arg(emitted.join("LambdaRunner.java"))
        .output()
        .unwrap();
    assert!(
        recompile.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&recompile.stdout),
        String::from_utf8_lossy(&recompile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&emitted)
        .arg("LambdaRunner")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "64\n");
}

#[test]
fn direct_int_and_this_plus_int_captures_inline_with_call_time_semantics() {
    let scratch = Scratch::new();
    let original = scratch.child("captured-lambda-original");
    fs::write(
        original.join("CaptureCases.java"),
        "import java.util.function.*;\n\
         public final class CaptureCases {\n\
           public IntUnaryOperator add(int base) { return x -> x + base; }\n\
           public IntSupplier bound(int delta) { return () -> this.number() + delta; }\n\
           public int number() { return -3; }\n\
         }\n",
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("CaptureCases.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join("CaptureCases.class")).unwrap();
    let snapshot = open_plain_jar("CaptureCases", &bytes);
    let helpers = [
        lambda_helper_name(&bytes, "add"),
        lambda_helper_name(&bytes, "bound"),
    ];
    let recovered = closed_class_source(&snapshot, "CaptureCases", &RecoveryEvidenceRequest::all());
    assert!(recovered.text.contains("return (int p0) -> p0 + arg1;"));
    assert!(
        recovered
            .text
            .contains("return () -> this.number() + arg1;")
    );
    for helper in &helpers {
        assert!(
            !recovered.text.contains(&format!("{helper}(")),
            "helper call or declaration leaked: {helper}\n{}",
            recovered.text
        );
    }
    for helper in &helpers {
        assert!(
            recovered
                .methods
                .iter()
                .any(|method| { method.item.name.raw().0 == helper.as_bytes() }),
            "physical helper method report was dropped for {helper}"
        );
    }
    let emitted = scratch.child("captured-lambda-emitted");
    fs::write(emitted.join("CaptureCases.java"), &recovered.text).unwrap();
    fs::write(
        emitted.join("Runner.java"),
        "public final class Runner { public static void main(String[] a) { CaptureCases c = new CaptureCases(); System.out.println(c.add(12).applyAsInt(-5) + \":\" + c.bound(2).getAsInt()); } }\n",
    )
    .unwrap();
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("CaptureCases.java"))
        .arg(emitted.join("Runner.java"))
        .output()
        .unwrap();
    assert!(
        recompile.status.success(),
        "{}\n{}",
        recovered.text,
        String::from_utf8_lossy(&recompile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&emitted)
        .arg("Runner")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "7:-1\n");
}

#[test]
fn effectful_capture_source_inlines_its_local_capture_once_with_call_time_semantics() {
    let scratch = Scratch::new();
    let original = scratch.child("captured-lambda-effect-original");
    fs::write(
        original.join("CaptureEffect.java"),
        "import java.util.function.*;\n\
         public final class CaptureEffect {\n\
           static int next() { return 3; }\n\
           static IntUnaryOperator effect() { int base = next(); return x -> x + base; }\n\
           static int run() { return effect().applyAsInt(4); }\n\
         }\n",
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("CaptureEffect.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join("CaptureEffect.class")).unwrap();
    let snapshot = open_plain_jar("CaptureEffect", &bytes);
    let recovered =
        closed_class_source(&snapshot, "CaptureEffect", &RecoveryEvidenceRequest::all());
    // The captured local is embedded exactly where the call already read it — once — and the
    // companion's physical method leaves the text.
    assert!(
        recovered
            .text
            .contains("return (int arg1) -> arg1 + local0;"),
        "{}",
        recovered.text
    );
    let helper = lambda_helper_name(&bytes, "effect");
    assert!(
        !recovered.text.contains(&format!("{helper}(")),
        "helper call or declaration leaked: {helper}\n{}",
        recovered.text
    );
    let emitted = scratch.child("captured-lambda-effect-emitted");
    fs::write(emitted.join("CaptureEffect.java"), &recovered.text).unwrap();
    fs::write(
        emitted.join("Runner.java"),
        "public class Runner { public static void main(String[] a) { System.out.println(CaptureEffect.run()); } }\n",
    )
    .unwrap();
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("CaptureEffect.java"))
        .arg(emitted.join("Runner.java"))
        .output()
        .unwrap();
    assert!(
        recompile.status.success(),
        "{}\n{}",
        recovered.text,
        String::from_utf8_lossy(&recompile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&emitted)
        .arg("Runner")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "7\n");
}

#[test]
fn phi_merged_capture_locals_inline_with_creation_time_values() {
    for (class, method, yes, no, inverted, debug) in [
        ("CapturePhi", "merged", 2_i32, 3_i32, false, false),
        ("RenamedCapture", "select", 11, -7, true, true),
    ] {
        let branch = if inverted {
            format!("if (!choose) captured = {no}; else captured = {yes};")
        } else {
            format!("if (choose) captured = {yes}; else captured = {no};")
        };
        let source = format!(
            "import java.util.function.*; public final class {class} {{\n\
             static IntUnaryOperator {method}(boolean choose) {{ int captured; {branch} return value -> value + captured; }}\n}}\n"
        );
        // Both closures exist before either runs. Alternating calls must retain their own
        // branch-selected capture, including Java int overflow at the arithmetic boundaries.
        let runner = format!(
            "public class Runner {{ public static void main(String[] args) {{\n\
             java.util.function.IntUnaryOperator yes = {class}.{method}(true);\n\
             java.util.function.IntUnaryOperator no = {class}.{method}(false);\n\
             for (int value : new int[] {{0, -5, Integer.MAX_VALUE, Integer.MIN_VALUE}}) {{\n\
               System.out.println(yes.applyAsInt(value)); System.out.println(no.applyAsInt(value));\n\
               System.out.println(yes.applyAsInt(value));\n\
             }} }} }}\n"
        );
        let mut expected = String::new();
        for value in [0_i32, -5, i32::MAX, i32::MIN] {
            for captured in [yes, no, yes] {
                expected.push_str(&format!("{}\n", value.wrapping_add(captured)));
            }
        }
        assert_phi_capture_replay(class, method, &source, &runner, &expected, debug);
    }
}

#[test]
fn phi_capture_branch_effects_happen_once_at_creation_not_at_invocation() {
    let source = "import java.util.function.*; public final class CaptureTiming {\n\
        static int calls;\n\
        static int next(int value) { calls = calls + 1; return value; }\n\
        static IntUnaryOperator merged(boolean choose) { int captured;\n\
          if (choose) captured = next(5); else captured = next(9);\n\
          return value -> value + captured;\n\
        }\n}\n";
    let runner = "public class Runner { public static void main(String[] args) {\n\
        java.util.function.IntUnaryOperator yes = CaptureTiming.merged(true);\n\
        java.util.function.IntUnaryOperator no = CaptureTiming.merged(false);\n\
        System.out.println(CaptureTiming.calls); CaptureTiming.calls = 99;\n\
        System.out.println(yes.applyAsInt(1)); System.out.println(no.applyAsInt(1));\n\
        System.out.println(yes.applyAsInt(-8)); System.out.println(no.applyAsInt(-8));\n\
        System.out.println(CaptureTiming.calls);\n\
    } }\n";
    assert_phi_capture_replay(
        "CaptureTiming",
        "merged",
        source,
        runner,
        "2\n6\n10\n-3\n1\n99\n",
        false,
    );
}

fn assert_phi_capture_replay(
    class: &str,
    method: &str,
    source: &str,
    runner: &str,
    expected: &str,
    debug: bool,
) {
    let scratch = Scratch::new();
    let original = scratch.child("phi-capture-original");
    fs::write(original.join(format!("{class}.java")), source).unwrap();
    fs::write(original.join("Runner.java"), runner).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", if debug { "-g" } else { "-g:none" }, "-d"])
        .arg(&original)
        .arg(original.join(format!("{class}.java")))
        .arg(original.join("Runner.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join(format!("{class}.class"))).unwrap();
    let helper = lambda_helper_name(&bytes, method);
    let snapshot = open_plain_jar(class, &bytes);
    let recovered = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::all());
    let essential = closed_class_source(&snapshot, class, &RecoveryEvidenceRequest::essential());
    assert_eq!(recovered.text, essential.text);
    assert!(matches!(
        recovered.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(matches!(
        essential.execution,
        ExecutionReport::Complete { .. }
    ));
    // A helper-name substring alone also matches the omission comment. Assert the actual
    // committed inline/omission state, not the obsolete blanket Phi-refusal premise.
    assert!(
        recovered
            .text
            .contains("lambda companion body inlined at invokedynamic@"),
        "{}",
        recovered.text
    );
    assert!(
        recovered
            .text
            .contains(&format!("omitted physical lambda helper \"{helper}\"")),
        "{}",
        recovered.text
    );
    assert!(
        !recovered.text.contains(&format!("{helper}(")),
        "{}",
        recovered.text
    );
    assert!(
        !recovered.text.contains(&format!("{helper}$jarde(")),
        "{}",
        recovered.text
    );
    assert!(!recovered.text.contains("@bytecode"), "{}", recovered.text);
    assert!(
        !recovered.text.contains("jarde_refused_body();"),
        "{}",
        recovered.text
    );
    assert!(
        !recovered
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "lambda_helper_projection_refused"),
        "{:?}",
        recovered.diagnostics
    );
    let emitted = scratch.child("phi-capture-emitted");
    // No source rewriting, removed comments, helper stubs or borrowing original class files.
    fs::write(emitted.join(format!("{class}.java")), &recovered.text).unwrap();
    fs::write(emitted.join("Runner.java"), runner).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join(format!("{class}.java")))
        .arg(emitted.join("Runner.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}\n{}",
        recovered.text,
        String::from_utf8_lossy(&compile.stderr)
    );
    for directory in [&original, &emitted] {
        let run = Command::new("java")
            .args(["-Xverify:all", "-cp"])
            .arg(directory)
            .arg("Runner")
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(
            run.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);
    }
}

#[test]
fn captured_lambda_ir_budget_stop_keeps_physical_helpers_and_does_not_inline() {
    let scratch = Scratch::new();
    let original = scratch.child("captured-lambda-budget-original");
    fs::write(
        original.join("CaptureBudget.java"),
        "import java.util.function.*;\n\
         public final class CaptureBudget {\n\
           IntUnaryOperator add(int base) { return x -> x + base; }\n\
           IntSupplier bound(int delta) { return () -> this.number() + delta; }\n\
           int number() { return -3; }\n\
         }\n",
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("CaptureBudget.java"))
        .output()
        .unwrap();
    assert!(compile.status.success());
    let bytes = fs::read(original.join("CaptureBudget.class")).unwrap();
    let helpers = [
        lambda_helper_name(&bytes, "add"),
        lambda_helper_name(&bytes, "bound"),
    ];
    let snapshot = open(&bytes);
    let complete = class_source(&snapshot, "CaptureBudget", &RecoveryEvidenceRequest::all());
    // The retained-emission anchor tables (`recover-fold-context-projection-preservation`) are
    // optional evidence charged after the projection's own critical path: shaving a few items
    // off the tail degrades them silently while the projection still commits and the request
    // still completes. The stop this test pins is the one *inside* the critical path, so the
    // limit walks back item by item until the run first stops — the first Partial is that edge.
    let stopped = {
        let mut stopped = None;
        for extra in 1.. {
            let mut limits = complete.limits.clone();
            limits.ir_items = complete.usage.ir_items.saturating_sub(extra);
            let outcome = Engine::new()
                .class_source_with_evidence(
                    slice::from_ref(&snapshot),
                    &request(&snapshot, "CaptureBudget"),
                    &RecoveryEvidenceRequest::all(),
                    &mut Budget::new(limits),
                )
                .unwrap();
            match outcome {
                OperationOutcome::Performed(report) => {
                    if !matches!(report.execution, jarde::ExecutionReport::Complete { .. }) {
                        stopped = Some(report);
                        break;
                    }
                }
                _ => break,
            }
            assert!(extra < 512, "the ir-items edge stays within a bounded walk");
        }
        stopped.expect("shaving the ir-items budget item by item stops the request")
    };
    assert!(stopped.text.contains(&helpers[0]));
    assert!(stopped.text.contains(&helpers[1]));
    assert!(
        !stopped
            .text
            .contains("inlined exact primitive lambda helper")
    );
    assert!(
        stopped.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "lambda_helper_projection_refused"
                || diagnostic.code.contains("budget")
                || diagnostic.message.contains("budget")
        }),
        "budget stop must remain visible: {:?}",
        stopped.diagnostics
    );

    let token = jarde::budget::CancellationToken::new();
    token.cancel();
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request(&snapshot, "CaptureBudget"),
            &RecoveryEvidenceRequest::all(),
            &mut Budget::with_cancellation_token(complete.limits.clone(), token),
        )
        .unwrap();
    assert!(
        matches!(outcome, OperationOutcome::Incomplete(_)),
        "pre-cancellation publishes no class-source text or helper omission: {outcome:?}"
    );
}

#[test]
fn captured_helper_handle_or_physical_flags_mismatch_refuses_omission() {
    let scratch = Scratch::new();
    let original = scratch.child("captured-lambda-identity-original");
    fs::write(
        original.join("CaptureIdentity.java"),
        "import java.util.function.*;\n\
         public final class CaptureIdentity {\n\
           IntUnaryOperator add(int base) { return x -> x + base; }\n\
           IntSupplier bound(int delta) { return () -> this.number() + delta; }\n\
           int number() { return -3; }\n\
         }\n",
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("CaptureIdentity.java"))
        .output()
        .unwrap();
    assert!(compile.status.success());
    let clean_bytes = fs::read(original.join("CaptureIdentity.class")).unwrap();
    let add_helper = lambda_helper_name(&clean_bytes, "add");
    let bound_helper = lambda_helper_name(&clean_bytes, "bound");

    let mut wrong_handle = clean_bytes.clone();
    let handle_offset = method_handle_kind_offset(&wrong_handle, &add_helper);
    assert_eq!(wrong_handle[handle_offset], 6);
    wrong_handle[handle_offset] = 7;
    let handle_snapshot = open(&wrong_handle);
    let handle_report = class_source(
        &handle_snapshot,
        "CaptureIdentity",
        &RecoveryEvidenceRequest::all(),
    );
    assert!(handle_report.text.contains(&add_helper));
    assert!(
        handle_report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "lambda_helper_projection_refused"
                && diagnostic.message.contains(&add_helper)
        }),
        "wrong handle must be visible as a refusal: {:?}",
        handle_report.diagnostics
    );

    let mut wrong_flags = clean_bytes;
    mutate_method_flag(&mut wrong_flags, &bound_helper, 0x0002);
    let flags_snapshot = open(&wrong_flags);
    let flags_report = class_source(
        &flags_snapshot,
        "CaptureIdentity",
        &RecoveryEvidenceRequest::all(),
    );
    assert!(flags_report.text.contains(&bound_helper));
    assert!(
        flags_report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "lambda_helper_projection_refused"
                && diagnostic.message.contains(&bound_helper)
        }),
        "wrong helper flags must be visible as a refusal: {:?}",
        flags_report.diagnostics
    );
}

#[test]
fn captured_int_parameter_precedes_sam_parameter_in_the_helper_mapping() {
    let scratch = Scratch::new();
    let original = scratch.child("captured-lambda-order-original");
    fs::write(
        original.join("CaptureOrder.java"),
        "import java.util.function.*;\n\
         public final class CaptureOrder {\n\
           IntUnaryOperator subtract(int base) { return x -> x - base; }\n\
         }\n",
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("CaptureOrder.java"))
        .output()
        .unwrap();
    assert!(compile.status.success());
    let bytes = fs::read(original.join("CaptureOrder.class")).unwrap();
    let snapshot = open_plain_jar("CaptureOrder", &bytes);
    let recovered = closed_class_source(&snapshot, "CaptureOrder", &RecoveryEvidenceRequest::all());
    assert!(recovered.text.contains("return (int p0) -> p0 - arg1;"));
    let helper = lambda_helper_name(&bytes, "subtract");
    assert!(
        !recovered.text.contains(&format!("{helper}(")),
        "helper call or declaration leaked: {helper}\n{}",
        recovered.text
    );
    let emitted = scratch.child("captured-lambda-order-emitted");
    fs::write(emitted.join("CaptureOrder.java"), recovered.text).unwrap();
    fs::write(
        emitted.join("Runner.java"),
        "public final class Runner { public static void main(String[] a) { System.out.println(new CaptureOrder().subtract(2).applyAsInt(5)); } }\n",
    )
    .unwrap();
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("CaptureOrder.java"))
        .arg(emitted.join("Runner.java"))
        .output()
        .unwrap();
    assert!(
        recompile.status.success(),
        "{}",
        String::from_utf8_lossy(&recompile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&emitted)
        .arg("Runner")
        .output()
        .unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "3\n");
}

#[test]
fn a_branchy_lambda_helper_renames_while_the_straight_one_inlines() {
    let scratch = Scratch::new();
    let original = scratch.child("lambda-helper-negative");
    fs::write(original.join("LambdaNegative.java"), "import java.util.function.*;\npublic final class LambdaNegative {\n  static IntUnaryOperator simple() { return x -> x + 1; }\n  static IntUnaryOperator branch() { return x -> x > 0 ? x : 0; }\n  static int run() { return simple().applyAsInt(4) + branch().applyAsInt(-7); }\n}\n").unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("LambdaNegative.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join("LambdaNegative.class")).unwrap();
    let simple_helper = lambda_helper_name(&bytes, "simple");
    let branch_helper = lambda_helper_name(&bytes, "branch");
    let snapshot = open_plain_jar("LambdaNegative", &bytes);
    let recovered =
        closed_class_source(&snapshot, "LambdaNegative", &RecoveryEvidenceRequest::all());
    // The straight body inlines and its physical method leaves the text; the conditional body
    // keeps its companion under the `$jarde` name javac never synthesizes, and the call names it.
    assert!(recovered.text.contains("return (int arg0) -> arg0 + 1;"));
    assert!(
        !recovered.text.contains(&format!("{simple_helper}(")),
        "the inlined companion leaked: {simple_helper}\n{}",
        recovered.text
    );
    assert!(recovered.text.contains(&format!("{branch_helper}$jarde(")));
    assert!(
        recovered
            .text
            .contains(&format!("private static int {branch_helper}$jarde("))
    );
    let emitted = scratch.child("lambda-negative-emitted");
    fs::write(emitted.join("LambdaNegative.java"), &recovered.text).unwrap();
    fs::write(
        emitted.join("Runner.java"),
        "public class Runner { public static void main(String[] a) { System.out.println(LambdaNegative.run()); } }\n",
    )
    .unwrap();
    let recompile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&emitted)
        .arg(emitted.join("LambdaNegative.java"))
        .arg(emitted.join("Runner.java"))
        .output()
        .unwrap();
    assert!(
        recompile.status.success(),
        "{}\n{}",
        recovered.text,
        String::from_utf8_lossy(&recompile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&emitted)
        .arg("Runner")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "5\n");
}

#[test]
fn an_overdeep_lambda_helper_renames_instead_of_walking_an_unbounded_body() {
    let scratch = Scratch::new();
    let original = scratch.child("lambda-helper-deep");
    let expression = format!("x{}", " + 1".repeat(300));
    fs::write(
        original.join("LambdaDeep.java"),
        format!(
            "import java.util.function.*;\npublic final class LambdaDeep {{\n  static IntUnaryOperator deep() {{ return x -> {expression}; }}\n}}\n"
        ),
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("LambdaDeep.java"))
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(original.join("LambdaDeep.class")).unwrap();
    let recovered = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let snapshot = open(&bytes);
            class_source(&snapshot, "LambdaDeep", &RecoveryEvidenceRequest::all())
        })
        .unwrap()
        .join()
        .expect("class-source completes on a standard two-megabyte thread");
    // The existing value-depth refusal remains in force; class-source preserves the renamed
    // physical helper instead of claiming the over-deep body as a structured inline.
    assert!(recovered.text.contains("lambda$deep$0$jarde"));
    assert!(
        recovered
            .text
            .contains("private static int lambda$deep$0$jarde(")
    );
}

#[test]
fn lambda_helper_projection_budget_stop_does_not_publish_partial_helpers() {
    let scratch = Scratch::new();
    let original = scratch.child("lambda-helper-budget");
    fs::write(original.join("LambdaBudget.java"), "import java.util.function.*;\npublic final class LambdaBudget {\n  static IntSupplier zero() { return () -> 7; }\n  static IntUnaryOperator one() { return x -> x + 1; }\n}\n").unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(original.join("LambdaBudget.java"))
        .output()
        .unwrap();
    assert!(compile.status.success());
    let bytes = fs::read(original.join("LambdaBudget.class")).unwrap();
    let helpers = [
        lambda_helper_name(&bytes, "zero"),
        lambda_helper_name(&bytes, "one"),
    ];
    let snapshot = open(&bytes);
    let complete = class_source(&snapshot, "LambdaBudget", &RecoveryEvidenceRequest::all());
    let mut stopped_between_helpers = None;
    for cut in (1..=2000).step_by(10) {
        let mut limits = complete.limits.clone();
        limits.output_bytes = complete.usage.output_bytes.saturating_sub(cut);
        let mut budget = Budget::new(limits);
        let outcome = Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snapshot),
                &request(&snapshot, "LambdaBudget"),
                &RecoveryEvidenceRequest::all(),
                &mut budget,
            )
            .unwrap();
        let OperationOutcome::Performed(report) = outcome else {
            panic!("expected a class-source report: {outcome:?}")
        };
        if report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "lambda_helper_projection_refused"
                && diagnostic
                    .message
                    .contains("projection stopped before atomic commit")
        }) {
            stopped_between_helpers = Some(report);
            break;
        }
    }
    let stopped = stopped_between_helpers
        .expect("a budget between helper projections must stop the atomic group");
    assert!(
        stopped.diagnostics.iter().any(|diagnostic| diagnostic.code
            == "lambda_helper_projection_refused"
            && diagnostic.message.contains(&helpers[1])
            && diagnostic
                .message
                .contains("projection stopped before atomic commit")),
        "the budget must stop while staging the second helper: {:?}",
        stopped.diagnostics
    );
    assert!(stopped.text.contains(&helpers[0]));
    assert!(stopped.text.contains(&helpers[1]));
    assert!(
        !stopped.text.contains("lambda companion body inlined"),
        "a stopped projection publishes no inlined site: {}",
        stopped.text
    );
    assert!(
        !stopped.text.contains("omitted physical lambda helper"),
        "a stopped projection omits no companion: {}",
        stopped.text
    );
}
