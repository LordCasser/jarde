//! P3 6.4: a string constant is read as Modified UTF-8, so a NUL stays a NUL.
//!
//! The committed fixture pins the original NUL regression. The runtime probe separately covers
//! isolated surrogates, a real U+FFFD, and a supplementary scalar after source recovery.

use jarde::*;
use jarde_reader::classfile::MethodSelector;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SAMPLE: &[u8] = include_bytes!("fixtures/p3-mutf8/v8/Controls.class");
static NEXT: AtomicU64 = AtomicU64::new(0);

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("class bytes open as a standalone CLASS")
}

fn class_source_of(snapshot: &ArtifactSnapshot, name: &str) -> ClassSourceReport {
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
            loader: LoaderId("app".to_owned()),
        },
    };
    match Engine::new()
        .class_source(slice::from_ref(snapshot), &request, &mut budget())
        .expect("a legal class-source request is answered")
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!("ambiguous class: {candidates:?}"),
        OperationOutcome::Incomplete(candidates) => {
            panic!("incomplete class selection: {candidates:?}")
        }
    }
}

fn member<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("no member `{name}`"))
}

fn text_of<'a>(report: &'a ClassSourceReport, name: &str) -> &'a str {
    &member(report, name).text
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after the epoch")
            .as_nanos();
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-utf16-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create an isolated UTF-16 comparison directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile_and_run(directory: &TempDir, name: &str, source: &str) -> (Vec<u8>, Vec<u8>) {
    let source_file = directory.0.join(format!("{name}.java"));
    fs::write(&source_file, source).expect("write Java source");
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&directory.0)
        .arg(&source_file)
        .output()
        .expect("javac is available");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(directory.0.join(format!("{name}.class"))).expect("read compiled class");
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(&directory.0)
        .arg(name)
        .output()
        .expect("java is available");
    assert!(
        run.status.success(),
        "java verification or execution failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    (bytes, run.stdout)
}

#[test]
fn a_nul_in_a_string_constant_is_presented_as_the_nul_it_is() {
    let snapshot = open(SAMPLE);
    let report = class_source_of(&snapshot, "Controls");
    let text = text_of(&report, "controls");
    assert!(text.contains("return \"a\\u0000b\";"), "{text}");
    assert_eq!(text.matches("\\u0000").count(), 1, "{text}");
    assert!(!text.contains('\u{fffd}'), "{text}");
}

#[test]
fn isolated_surrogates_round_trip_and_literal_origins_follow_physical_bytecode() {
    let mut literal_bcis = Vec::new();
    for (name, marker, generated_methods) in [
        ("RenamedProbe", "int marker = 19;", 0usize),
        ("WidePoolProbe", "int marker = 201;", 140usize),
    ] {
        let original = TempDir::new();
        let recovered = TempDir::new();
        let methods = (0..generated_methods)
            .map(|index| format!(" static String p{index}() {{ return \"field-{index}\"; }}\n"))
            .collect::<String>();
        let source = format!(
            r#"public class {name} {{
{methods}
 static String value() {{ {marker} return "m\ud801n"; }}
 static String low() {{ return "x\udc00y"; }}
 static String replacement() {{ return "x\ufffdy"; }}
 static String mixed() {{ return "正在😀a\ud800b\udc00c\000z"; }}
 public static void main(String[] a) {{ for (String s : new String[] {{ value(), low(), replacement(), mixed() }}) {{ for (char c : s.toCharArray()) System.out.printf("%04x", (int)c); System.out.println(); }} }}
}}"#
        );
        let (bytes, original_output) = compile_and_run(&original, name, &source);
        let snapshot = open(&bytes);
        let physical = Engine::new()
            .inspect_method_bytecode(
                &snapshot,
                ClassTarget::Root,
                MethodSelector {
                    name: JvmBytes(b"value".to_vec()),
                    descriptor: JvmBytes(b"()Ljava/lang/String;".to_vec()),
                },
                &mut budget(),
            )
            .expect("value bytecode is inspectable");
        assert!(
            physical.inspection.stopped_at.is_none(),
            "{:?}",
            physical.inspection.stopped_at
        );
        let literal = physical
            .inspection
            .instructions
            .iter()
            .find(|instruction| instruction.opcode == 0x12 || instruction.opcode == 0x13)
            .expect("value contains an ldc instruction");
        assert!(
            literal.bci > 0,
            "the leading independent statement moves the literal: {literal:?}"
        );
        assert_eq!(
            literal.opcode,
            if generated_methods == 0 { 0x12 } else { 0x13 },
            "{literal:?}"
        );
        assert!(literal.constant_pool_index.is_some(), "{literal:?}");
        literal_bcis.push(literal.bci);

        let report = class_source_of(&snapshot, name);
        let value_text = text_of(&report, "value");
        assert!(value_text.contains("\\ud801"), "{value_text}");
        let ClassSourceOutcome::Recovered { report: body, .. } = &member(&report, "value").outcome
        else {
            panic!("value method did not recover");
        };
        assert!(
            body.source_map.segments().iter().any(|segment| {
                segment.text(&body.text).contains("\\ud801")
                    && segment.origin().primary().bci() == literal.bci
                    && segment.origin().primary().provenance()
                        == jarde_java::source_map::Provenance::Direct
            }),
            "escaped literal must directly originate at physical BCI {}: {:?}",
            literal.bci,
            body.source_map.segments()
        );
        assert!(text_of(&report, "low").contains("\\udc00"));
        assert!(text_of(&report, "replacement").contains('�'));
        assert!(text_of(&report, "mixed").contains("正在😀"));
        assert!(text_of(&report, "mixed").contains("\\ud800"));
        assert!(text_of(&report, "mixed").contains("\\udc00"));

        let (_, recovered_output) = compile_and_run(&recovered, name, &report.text);
        assert_eq!(
            recovered_output, original_output,
            "UTF-16 code units changed for {name}"
        );
    }
    assert_ne!(
        literal_bcis[0], literal_bcis[1],
        "the compact and wide-pool literals must have different physical BCIs"
    );
}
