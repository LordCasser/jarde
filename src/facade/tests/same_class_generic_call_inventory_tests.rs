use super::*;
use std::io::Read;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const SOURCE: &str = "public class IndependentChains<T> {\n\
    public T identity(T value) { return value; }\n\
    public T relay(T value) { return identity(identity(value)); }\n\
    public T untouched(T value) { return value; }\n\
}\n";

struct TempDirectory(std::path::PathBuf);

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile_fixture() -> Vec<u8> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "jarde-generic-call-inventory-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("the fixture directory is created");
    let _directory = TempDirectory(directory.clone());
    let empty_path = directory.join("empty");
    std::fs::create_dir(&empty_path).expect("the empty Java lookup path is created");
    let source_path = directory.join("IndependentChains.java");
    std::fs::write(&source_path, SOURCE).expect("the fixture source is written");
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-classpath"])
        .arg(&empty_path)
        .arg("-sourcepath")
        .arg(&empty_path)
        .arg(&source_path)
        .current_dir(&directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut bytes = Vec::new();
    std::fs::File::open(directory.join("IndependentChains.class"))
        .expect("the class file is written")
        .read_to_end(&mut bytes)
        .expect("the class file is read");
    bytes
}

fn recover(bytes: Vec<u8>) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = Budget::new(task_limits(&[]).expect("task limits are valid"));
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes), &mut budget)
        .expect("the class file opens");
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("IndependentChains"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: crate::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    match engine
        .class_source(std::slice::from_ref(&snapshot), &request, &mut budget)
        .expect("class-source recovery runs")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("the fixture produces one class-source report: {other:?}"),
    }
}

#[test]
fn incomplete_expected_inventory_rolls_back_only_its_call_component() {
    let bytes = compile_fixture();
    let baseline = recover(bytes.clone());
    for method in ["identity", "relay", "untouched"] {
        assert!(
            baseline
                .text
                .contains(&format!("public T {method}(T arg1)")),
            "the unfaulted source projects {method}"
        );
    }
    for (fault_kind, expected_hits) in [
        (GenericCallInventoryTestFaultKind::DropOneExpected, 1),
        (GenericCallInventoryTestFaultKind::DropAllExpected, 1),
    ] {
        let fault =
            GenericCallInventoryTestFaultGuard::install(b"IndependentChains", b"relay", fault_kind);
        let report = recover(bytes.clone());
        assert!(
            fault.hits() >= expected_hits,
            "the requested fault is applied"
        );
        drop(fault);

        assert!(
            report
                .text
                .contains("public java.lang.Object identity(java.lang.Object arg1)"),
            "the affected callee is restored to its erased header"
        );
        assert!(
            report
                .text
                .contains("public java.lang.Object relay(java.lang.Object arg1)"),
            "the affected caller is restored with the same transaction"
        );
        assert!(
            report.text.contains("public T untouched(T arg1)"),
            "the independent leaf stays projected"
        );
        for method in ["identity", "relay"] {
            assert!(
                report.methods.iter().any(|method_record| {
                    method_record.markers.iter().any(|marker| {
                        marker.contains(&format!(
                            "generic Signature projection refused for `{method}"
                        ))
                    })
                }),
                "the rollback records a refusal for {method}"
            );
        }
    }
}
