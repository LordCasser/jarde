//! Public Engine regression: `Child.taken` inherits `read` through `Mid`, whose defining loader
//! is `parent`. `app` is child-first and also defines a same-named `Gate` with a different arity
//! and `read` descriptor. A typed `Gate<String>` spelling is not valid in `Child`'s source
//! namespace, so the presentation keeps the erased member and must not publish the decoy.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const OBJECT_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-bound-type-identities-r1/platform/java/lang/Object.class"
);
const STRING_CLASS: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-bound-type-identities-r1/platform/java/lang/String.class"
);

const REAL_GATE: &str = "package flow;\npublic interface Gate<T> {\n    T read();\n}\n";
const MID: &str = "package flow;\npublic class Mid implements Gate<String> {\n    public String read() {\n        return null;\n    }\n}\n";
const CHILD: &str = "package flow;\npublic class Child extends Mid {\n    public String taken() {\n        return read();\n    }\n\n    public static String run() {\n        return new Child().taken();\n    }\n}\n";
const DECOY_GATE: &str = "package flow;\npublic interface Gate<K, V> {\n    V read(K key);\n}\n";
const DRIVE: &str = "public class Drive {\n    public static void main(String[] args) {\n        System.out.println(String.valueOf(flow.Child.run()));\n    }\n}\n";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `JAVA_HOME` selects a JDK when one is set. Otherwise `javac` and `java` come from `PATH`.
fn java_bin(name: &str) -> PathBuf {
    match std::env::var_os("JAVA_HOME") {
        Some(home) => PathBuf::from(home).join("bin").join(name),
        None => PathBuf::from(name),
    }
}

fn scratch() -> Scratch {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "jarde-s2b-loader-hierarchy-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("scratch directory");
    Scratch(path)
}

fn succeed(output: &Output, what: &str) {
    assert!(
        output.status.success(),
        "{what}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn compile(out: &Path, sources: &[(&str, &str)]) {
    std::fs::create_dir_all(out).expect("compile directory");
    let paths: Vec<PathBuf> = sources
        .iter()
        .map(|(name, text)| {
            let path = out.join(name);
            std::fs::write(&path, text).expect("source");
            path
        })
        .collect();
    let output = Command::new(java_bin("javac"))
        .args(["--release", "8", "-g", "-d"])
        .arg(out)
        .args(&paths)
        .output()
        .expect("javac starts");
    succeed(&output, "javac");
}

fn jar(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("jar entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).expect("jar bytes");
            let (_, descriptor) = writer.finish().expect("jar entry closes");
            entry.finish(descriptor).expect("jar record finishes");
        }
        archive.finish().expect("jar closes");
    }
    output.into_inner()
}

fn class_bytes_id(bytes: &[u8]) -> ClassBytesId {
    ClassBytesId {
        digest: Digest(blake3::hash(bytes).to_hex().to_string()),
        length: u64::try_from(bytes.len()).expect("class length"),
    }
}

fn root(snapshot: &ArtifactSnapshot) -> LoadRoot {
    LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".to_owned()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    }
}

fn domain(
    loader: &str,
    parent: Option<&str>,
    delegation: DelegationPolicy,
    roots: Vec<LoadRoot>,
) -> LoadDomain {
    LoadDomain {
        loader: LoaderId(loader.to_owned()),
        parent_loader: parent.map(|name| LoaderId(name.to_owned())),
        delegation,
        roots,
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    }
}

fn request(
    app: &ArtifactSnapshot,
    parent: &ArtifactSnapshot,
    boot: &ArtifactSnapshot,
) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("flow/Child"),
        },
        environment: EnvironmentRequest {
            snapshot: app.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::ExplicitDomains {
                domains: vec![
                    domain(
                        "app",
                        Some("parent"),
                        DelegationPolicy::ChildFirst,
                        vec![root(app)],
                    ),
                    domain(
                        "parent",
                        Some("boot"),
                        DelegationPolicy::ParentFirst,
                        vec![root(parent)],
                    ),
                    domain(
                        "boot",
                        None,
                        DelegationPolicy::ParentFirst,
                        vec![root(boot)],
                    ),
                ],
                providers: Vec::new(),
            },
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    }
}

fn present(
    app: &ArtifactSnapshot,
    parent: &ArtifactSnapshot,
    boot: &ArtifactSnapshot,
) -> ClassSourceReport {
    let outcome = Engine::new()
        .class_source(
            &[app.clone(), parent.clone(), boot.clone()],
            &request(app, parent, boot),
            &mut task_budget(&[]).expect("class-source budget"),
        )
        .expect("class-source request is valid");
    match outcome {
        OperationOutcome::Performed(report) => report,
        other => panic!("flow/Child did not resolve uniquely: {other:?}"),
    }
}

fn method<'a>(report: &'a ClassSourceReport, name: &[u8]) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == name)
        .unwrap_or_else(|| panic!("missing method {}", String::from_utf8_lossy(name)))
}

fn recovered<'a>(report: &'a ClassSourceReport, name: &[u8]) -> &'a RecoveryReport {
    match &method(report, name).outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!(
            "{} was not recovered: {other:?}",
            String::from_utf8_lossy(name)
        ),
    }
}

fn entry_name(definition: &PhysicalDefinitionId) -> Option<&[u8]> {
    definition
        .location
        .entry()
        .map(|entry| entry.raw_name.0.as_slice())
}

fn dependency_lines(dependencies: &[jarde_java::artifact::ArtifactDependency]) -> String {
    dependencies
        .iter()
        .map(|dependency| {
            format!(
                "loader={} snapshot={} name={} digest={}",
                dependency.loader.0,
                dependency.definition.snapshot().0,
                entry_name(&dependency.definition)
                    .map(String::from_utf8_lossy)
                    .unwrap_or_default(),
                dependency.definition.class_bytes.digest.0
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn seen(report: &ClassSourceReport) -> String {
    let methods = report
        .methods
        .iter()
        .map(|method| {
            let dependencies = match &method.outcome {
                ClassSourceOutcome::Recovered { report, .. } => report
                    .artifact
                    .binding()
                    .map(|binding| dependency_lines(binding.dependencies()))
                    .unwrap_or_else(|| "<unbound>".to_owned()),
                other => format!("<not recovered: {other:?}>"),
            };
            format!(
                "METHOD {} deps:\n{dependencies}\nTEXT:\n{}",
                String::from_utf8_lossy(&method.item.identity.name.0),
                method.text
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "DECL:{:?}\nREFUSAL:{:?}\nEXECUTION:{:?}\nTEXT:\n{}\n{methods}",
        report
            .declaration
            .as_ref()
            .map(|declaration| &declaration.declaration),
        report
            .declaration
            .as_ref()
            .and_then(|declaration| declaration.generic_refusal.as_deref()),
        report.execution,
        report.text
    )
}

fn selects(
    dependencies: &[jarde_java::artifact::ArtifactDependency],
    loader: &LoaderId,
    snapshot: &SnapshotId,
    name: &[u8],
    bytes: &[u8],
) -> bool {
    dependencies.iter().any(|dependency| {
        dependency.loader == *loader
            && dependency.definition.snapshot() == snapshot
            && entry_name(&dependency.definition) == Some(name)
            && dependency.definition.class_bytes == class_bytes_id(bytes)
    })
}

fn place(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("class directory");
    }
    std::fs::write(path, bytes).expect("class file");
}

fn run_java(classpath: &str) -> String {
    let output = Command::new(java_bin("java"))
        .args(["-Xverify:all", "-cp", classpath, "Drive"])
        .output()
        .expect("java starts");
    succeed(&output, "java Drive");
    String::from_utf8(output.stdout).expect("stdout is utf-8")
}

#[test]
fn app_decoy_gate_does_not_publish_over_the_parent_definition() {
    let scratch = scratch();
    let real_out = scratch.0.join("real");
    let decoy_out = scratch.0.join("decoy");
    compile(
        &real_out,
        &[
            ("Gate.java", REAL_GATE),
            ("Mid.java", MID),
            ("Child.java", CHILD),
        ],
    );
    compile(&decoy_out, &[("Gate.java", DECOY_GATE)]);
    let child_bytes = std::fs::read(real_out.join("flow/Child.class")).expect("Child.class");
    let mid_bytes = std::fs::read(real_out.join("flow/Mid.class")).expect("Mid.class");
    let gate_bytes = std::fs::read(real_out.join("flow/Gate.class")).expect("real Gate.class");
    let decoy_bytes = std::fs::read(decoy_out.join("flow/Gate.class")).expect("decoy Gate.class");
    assert_ne!(
        class_bytes_id(&gate_bytes),
        class_bytes_id(&decoy_bytes),
        "the decoy must differ in arity and descriptor from the real Gate"
    );

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("open budget");
    let app = engine
        .open(
            ArtifactInput::bytes(jar(&[
                (b"flow/Child.class", &child_bytes),
                (b"flow/Gate.class", &decoy_bytes),
            ])),
            &mut open_budget,
        )
        .expect("app snapshot opens");
    let parent = engine
        .open(
            ArtifactInput::bytes(jar(&[
                (b"flow/Mid.class", &mid_bytes),
                (b"flow/Gate.class", &gate_bytes),
            ])),
            &mut open_budget,
        )
        .expect("parent snapshot opens");
    let boot = engine
        .open(
            ArtifactInput::bytes(jar(&[
                (b"java/lang/Object.class", OBJECT_CLASS),
                (b"java/lang/String.class", STRING_CLASS),
            ])),
            &mut open_budget,
        )
        .expect("boot snapshot opens");

    let report = present(&app, &parent, &boot);
    let picture = seen(&report);
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "{picture}"
    );
    assert_eq!(report.class.snapshot(), app.id(), "{picture}");
    assert_eq!(
        report.class.class_bytes,
        class_bytes_id(&child_bytes),
        "{picture}"
    );
    let declaration = report.declaration.as_ref().expect("class declaration");
    assert!(
        declaration.generic_refusal.is_none(),
        "Child has no generic header of its own: {picture}"
    );
    assert!(
        declaration.declaration.contains("extends flow.Mid"),
        "{picture}"
    );
    assert!(
        !declaration.declaration.contains('<'),
        "Child does not publish a typed parent in the app namespace\n{picture}"
    );
    assert!(
        !report.text.contains("Gate<"),
        "a typed Gate spelling is invalid beside the app decoy\n{picture}"
    );
    let taken_method = method(&report, b"taken");
    assert!(
        !taken_method.text.contains("Gate"),
        "taken must not publish either Gate\n{picture}"
    );
    let taken = recovered(&report, b"taken");
    assert_eq!(
        taken.content,
        RecoveryContent::ContainsStatements,
        "{picture}"
    );
    assert!(
        taken.text.contains("read()"),
        "the erased inherited call stays a no-argument read\n{picture}"
    );
    let binding = taken
        .artifact
        .binding()
        .expect("taken publishes a selected-read binding");
    let parent_loader = LoaderId("parent".to_owned());
    assert!(
        selects(
            binding.dependencies(),
            &parent_loader,
            parent.id(),
            b"flow/Mid.class",
            &mid_bytes
        ),
        "taken must bind the parent definition of Mid\n{picture}"
    );
    assert!(
        selects(
            binding.dependencies(),
            &parent_loader,
            parent.id(),
            b"flow/Gate.class",
            &gate_bytes
        ),
        "taken must bind the real Gate elected from Mid's defining loader\n{picture}"
    );
    assert!(
        binding.dependencies().iter().all(|dependency| {
            dependency.definition.class_bytes != class_bytes_id(&decoy_bytes)
                || dependency.loader.0 == "app"
        }),
        "the decoy is not a parent-loader definition\n{picture}"
    );

    let selected = scratch.0.join("selected");
    let recovered_out = scratch.0.join("recovered");
    let driver_out = scratch.0.join("driver");
    place(&selected.join("flow/Mid.class"), &mid_bytes);
    place(&selected.join("flow/Gate.class"), &gate_bytes);
    assert!(!selected.join("flow/Child.class").exists());
    std::fs::write(scratch.0.join("Child.java"), &report.text).unwrap();
    std::fs::write(scratch.0.join("Drive.java"), DRIVE).unwrap();
    let recompiled = Command::new(java_bin("javac"))
        .args(["--release", "8", "-cp"])
        .arg(&selected)
        .arg("-d")
        .arg(&recovered_out)
        .arg(scratch.0.join("Child.java"))
        .output()
        .expect("recompile javac");
    succeed(
        &recompiled,
        &format!(
            "unchanged engine text did not recompile against the selected classpath\n{picture}"
        ),
    );
    assert!(!recovered_out.join("flow/Mid.class").exists());
    assert!(!recovered_out.join("flow/Gate.class").exists());
    let driver = Command::new(java_bin("javac"))
        .args(["--release", "8", "-cp"])
        .arg(&real_out)
        .arg("-d")
        .arg(&driver_out)
        .arg(scratch.0.join("Drive.java"))
        .output()
        .expect("drive javac");
    succeed(&driver, "Drive.java");
    assert!(!driver_out.join("flow").exists());
    let expected = run_java(&format!("{}:{}", real_out.display(), driver_out.display()));
    assert_eq!(expected, "null\n");
    let recovered_run = run_java(&format!(
        "{}:{}:{}",
        recovered_out.display(),
        selected.display(),
        driver_out.display()
    ));
    assert_eq!(
        recovered_run, expected,
        "recompiled text diverged from the unmodified target"
    );

    let missing_parent = engine
        .open(
            ArtifactInput::bytes(jar(&[(b"flow/Mid.class", &mid_bytes)])),
            &mut task_budget(&[]).expect("missing-parent open budget"),
        )
        .expect("parent without Gate opens");
    let refused = present(&app, &missing_parent, &boot);
    let refused_picture = seen(&refused);
    assert!(
        !refused.text.contains("Gate<"),
        "a missing parent Gate must not publish a typed Gate from the visible app decoy\n{refused_picture}"
    );
    let refused_taken = recovered(&refused, b"taken");
    let refused_binding = refused_taken
        .artifact
        .binding()
        .expect("the erased taken body still has a selected-read binding");
    assert!(
        selects(
            refused_binding.dependencies(),
            &parent_loader,
            missing_parent.id(),
            b"flow/Mid.class",
            &mid_bytes
        ),
        "{refused_picture}"
    );
    assert!(
        refused_binding.dependencies().iter().all(|dependency| {
            entry_name(&dependency.definition) != Some(b"flow/Gate.class")
                || dependency.definition.class_bytes != class_bytes_id(&decoy_bytes)
        }),
        "the visible decoy is not an elected Gate dependency\n{refused_picture}"
    );
    assert!(
        refused_binding.dependencies().iter().all(|dependency| {
            !(dependency.loader == parent_loader
                && entry_name(&dependency.definition) == Some(b"flow/Gate.class"))
        }),
        "the parent loader has no Gate to elect\n{refused_picture}"
    );
    assert!(
        !method(&refused, b"taken").text.contains("Gate"),
        "{refused_picture}"
    );
}
