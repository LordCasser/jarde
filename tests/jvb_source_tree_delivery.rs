//! JV-B acceptance suite: artifact-level `.java` source tree and machine-readable manifest
//! delivery across standalone `.class`, JAR, WAR/nested JAR, MR-JAR, duplicate definitions,
//! optional budgeted resource copying, path traversal refusal, nested-class folding, determinism,
//! cancellation, tight-budget stop, and pre-existing file I/O refusal.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::slice;

use jarde::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "jarde-jvb-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create tempdir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut count = 0u16;
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let offset = u32::try_from(out.len()).expect("zip offset fits u32");
        let crc = crc32(data);
        let len = u32::try_from(data.len()).expect("entry len fits u32");
        let name_len = u16::try_from(name_bytes.len()).expect("name len fits u16");

        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
        count += 1;
    }
    let cd_offset = u32::try_from(out.len()).expect("cd offset fits u32");
    let cd_size = u32::try_from(central.len()).expect("cd size fits u32");
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
        }
    }
    !crc
}

fn compile_java8(dir: &std::path::Path, file_name: &str, source: &str) -> Vec<u8> {
    let src = dir.join(file_name);
    if let Some(parent) = src.parent() {
        fs::create_dir_all(parent).expect("create src parent");
    }
    fs::write(&src, source).expect("write java source");
    let out = Command::new("javac")
        .args(["--release", "8", "-d"])
        .arg(dir)
        .arg(&src)
        .output()
        .expect("run javac");
    assert!(
        out.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let class_file = dir.join(file_name.replace(".java", ".class"));
    fs::read(class_file).expect("read compiled class")
}

fn default_env(snapshot: &ArtifactSnapshot, policy: EnvironmentPolicy) -> EnvironmentRequest {
    EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    }
}

fn strip_elapsed(manifest: &mut SourceTreeManifest) {
    manifest.usage.elapsed_millis = 0;
    match &mut manifest.execution {
        ExecutionReport::Complete { usage }
        | ExecutionReport::Partial { usage, .. }
        | ExecutionReport::Cancelled { usage }
        | ExecutionReport::Failed { usage, .. } => usage.elapsed_millis = 0,
    }
    for unit in &mut manifest.units {
        if let Some(exec) = &mut unit.class_execution {
            match exec {
                ExecutionReport::Complete { usage }
                | ExecutionReport::Partial { usage, .. }
                | ExecutionReport::Cancelled { usage }
                | ExecutionReport::Failed { usage, .. } => usage.elapsed_millis = 0,
            }
        }
    }
}

#[test]
fn standalone_class_war_nested_jar_and_mr_jar_deliver_deterministically_without_silent_loss() {
    let work = TempDir::new("matrix");
    let class_a = compile_java8(
        &work.0,
        "demo/Alpha.java",
        "package demo;\npublic class Alpha { public int calc(int x) { return x + 1; } }\n",
    );
    let class_b = compile_java8(
        &work.0,
        "demo/Beta.java",
        "package demo;\npublic class Beta { public int calc(int x) { return x * 2; } }\n",
    );
    let class_a_v17 = compile_java8(
        &work.0,
        "demo/Alpha.java",
        "package demo;\npublic class Alpha { public int calc(int x) { return x + 17; } }\n",
    );

    let engine = Engine::new();

    // 1. Standalone .class
    let mut budget = task_budget(&[]).expect("budget");
    let class_snap = engine
        .open(ArtifactInput::bytes(class_a.clone()), &mut budget)
        .expect("open standalone class");
    let single_out = work.0.join("single_out");
    let single_req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&class_snap, EnvironmentPolicy::SingleClass),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let single_manifest = engine
        .export_source_tree(
            slice::from_ref(&class_snap),
            &single_req,
            &single_out,
            &mut budget,
        )
        .expect("export standalone class");
    assert_eq!(single_manifest.schema, SOURCE_TREE_MANIFEST_SCHEMA);
    assert_eq!(
        single_manifest.delivery_kind,
        SourceTreeDeliveryKind::BrowseAuditTree
    );
    assert!(matches!(
        single_manifest.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_eq!(single_manifest.units.len(), 1);
    assert_eq!(
        single_manifest.units[0].relative_path.as_deref(),
        Some("sources/demo/Alpha.java")
    );
    assert_eq!(single_manifest.units[0].outcome, SourceUnitOutcome::Written);
    assert!(single_out.join("sources/demo/Alpha.java").is_file());

    // 2. WAR with nested JAR + MR-JAR versioned entry + resources, run twice for determinism.
    let nested_jar = store_zip(&[
        ("demo/Beta.class", &class_b),
        ("nested.properties", b"k=nested\n"),
    ]);
    let war_bytes = store_zip(&[
        (
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\nMulti-Release: true\n",
        ),
        ("WEB-INF/classes/demo/Alpha.class", &class_a),
        ("META-INF/versions/17/demo/Alpha.class", &class_a_v17),
        ("WEB-INF/lib/inner.jar", &nested_jar),
        ("config/app.properties", b"mode=audit\n"),
    ]);

    let run_war = |dir_name: &str, copy_resources: bool| -> SourceTreeManifest {
        let mut b = task_budget(&[]).expect("budget");
        let snap = engine
            .open(ArtifactInput::bytes(war_bytes.clone()), &mut b)
            .expect("open war");
        let tree = engine
            .enumerate_artifact_tree(&snap, &mut b)
            .expect("enumerate war tree");
        let root_container = tree.containers[0].origin.root_container.clone();
        let mut env = default_env(&snap, EnvironmentPolicy::PlainJar);
        env.scope = PhysicalScope::ArtifactTree { root_container };
        let req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_8,
            environment: env,
            copy_resources,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: None,
            style: EmissionStyle::Ergonomic,
        };
        engine
            .export_source_tree(slice::from_ref(&snap), &req, &work.0.join(dir_name), &mut b)
            .expect("export war")
    };

    // With copy_resources = false: all 3 physical classes delivered, all resources omitted.
    let no_res = run_war("war_no_res", false);
    assert_eq!(
        no_res.units.len(),
        3,
        "base Alpha + MR17 Alpha + nested Beta"
    );
    assert!(
        no_res
            .units
            .iter()
            .all(|u| u.outcome == SourceUnitOutcome::Written)
    );
    assert!(
        no_res
            .resources
            .iter()
            .all(|r| r.outcome == ResourceDeliveryOutcome::Omitted && r.bytes_written == 0)
    );
    assert!(!work.0.join("war_no_res/resources").exists());

    // With copy_resources = true: deterministic across two runs.
    let mut run1 = run_war("war_run1", true);
    let mut run2 = run_war("war_run2", true);
    assert_eq!(run1.units.len(), 3);
    assert!(
        run1.units
            .iter()
            .all(|u| u.outcome == SourceUnitOutcome::Written)
    );
    let paths: Vec<&str> = run1
        .units
        .iter()
        .filter_map(|u| u.relative_path.as_deref())
        .collect();
    assert!(paths.contains(&"sources/demo/Alpha.java"));
    assert!(paths.contains(&"sources/__mr_versions_17/demo/Alpha.java"));
    assert!(
        paths
            .iter()
            .any(|p| p.starts_with("sources/__nested/") && p.ends_with("/demo/Beta.java"))
    );
    assert!(
        work.0
            .join("war_run1/resources/config/app.properties")
            .is_file()
    );
    assert_eq!(
        fs::read(work.0.join("war_run1/resources/config/app.properties")).unwrap(),
        b"mode=audit\n"
    );

    strip_elapsed(&mut run1);
    strip_elapsed(&mut run2);
    assert_eq!(run1, run2, "same input/config produces identical manifest");
}

#[test]
fn duplicate_classes_never_overwrite_and_respect_path_policy() {
    let work = TempDir::new("dups");
    let v1 = compile_java8(
        &work.0,
        "dup/Same.java",
        "package dup;\npublic class Same { public int tag() { return 1; } }\n",
    );
    let v2 = compile_java8(
        &work.0,
        "dup/Same.java",
        "package dup;\npublic class Same { public int tag() { return 2; } public int extra() { return 9; } }\n",
    );
    let jar = store_zip(&[("dup/Same.class", &v1), ("dup/Same.class", &v2)]);
    let engine = Engine::new();

    // DisambiguatePhysical preserves both definitions on disk without overwriting.
    let mut b1 = task_budget(&[]).expect("budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar.clone()), &mut b1)
        .expect("open dup jar");
    let req_disambig = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let out1 = work.0.join("out_disambig");
    let m1 = engine
        .export_source_tree(slice::from_ref(&snap), &req_disambig, &out1, &mut b1)
        .expect("export disambig");
    assert_eq!(m1.units.len(), 2);
    assert!(
        m1.units
            .iter()
            .all(|u| u.outcome == SourceUnitOutcome::Written),
        "both duplicate definitions must be written without overwrite: {:?}",
        m1.units
            .iter()
            .map(|u| (&u.relative_path, &u.outcome))
            .collect::<Vec<_>>()
    );
    assert!(!m1.units[0].collision_disambiguated);
    assert!(m1.units[1].collision_disambiguated);
    let p0 = m1.units[0].relative_path.as_deref().unwrap();
    let p1 = m1.units[1].relative_path.as_deref().unwrap();
    assert_ne!(p0, p1);
    assert_ne!(
        fs::read_to_string(out1.join(p0)).unwrap(),
        fs::read_to_string(out1.join(p1)).unwrap()
    );
    assert!(
        m1.diagnostics
            .iter()
            .any(|d| d.code == "source_tree_duplicate_path")
    );

    // RefuseCollision refuses the second entry and never publishes Complete.
    let mut b2 = task_budget(&[]).expect("budget");
    let snap2 = engine
        .open(ArtifactInput::bytes(jar), &mut b2)
        .expect("open dup jar");
    let req_refuse = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap2, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::RefuseCollision,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let out2 = work.0.join("out_refuse");
    let m2 = engine
        .export_source_tree(slice::from_ref(&snap2), &req_refuse, &out2, &mut b2)
        .expect("export refuse");
    assert!(!matches!(m2.execution, ExecutionReport::Complete { .. }));
    assert_eq!(m2.units[0].outcome, SourceUnitOutcome::Written);
    assert!(matches!(
        m2.units[1].outcome,
        SourceUnitOutcome::SkippedCollision { .. }
    ));
}

#[test]
fn path_traversal_cancellation_budget_stop_and_existing_file_refusal_stay_honest() {
    let work = TempDir::new("faults");
    let cls = compile_java8(
        &work.0,
        "safe/Ok.java",
        "package safe;\npublic class Ok { public int f() { return 42; } }\n",
    );
    let jar_with_traversal = store_zip(&[
        ("safe/Ok.class", &cls),
        ("../escape.txt", b"must-not-escape"),
        ("good.txt", b"safe-resource"),
    ]);
    let engine = Engine::new();

    // 1. Path traversal refused without touching outside output_dir; top-level execution non-Complete.
    let mut b_trav = task_budget(&[]).expect("budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar_with_traversal), &mut b_trav)
        .expect("open traversal jar");
    let out_trav = work.0.join("out_trav");
    let req_trav = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: true,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let m_trav = engine
        .export_source_tree(slice::from_ref(&snap), &req_trav, &out_trav, &mut b_trav)
        .expect("export traversal jar");
    assert!(!matches!(
        m_trav.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        !work.0.join("escape.txt").exists(),
        "traversal must never write outside output_dir"
    );
    assert!(out_trav.join("resources/good.txt").is_file());
    assert!(
        m_trav
            .resources
            .iter()
            .any(|r| matches!(r.outcome, ResourceDeliveryOutcome::RefusedPath { .. }))
    );

    // 2. Pre-cancelled token writes nothing and returns Cancelled.
    let token = CancellationToken::new();
    token.cancel();
    let mut b_cancel =
        Budget::with_cancellation_token(task_budget(&[]).unwrap().limits().clone(), token);
    let out_cancel = work.0.join("out_cancel");
    let m_cancel = engine
        .export_source_tree(
            slice::from_ref(&snap),
            &req_trav,
            &out_cancel,
            &mut b_cancel,
        )
        .expect("cancelled export");
    assert!(matches!(
        m_cancel.execution,
        ExecutionReport::Cancelled { .. }
    ));
    assert!(m_cancel.units.is_empty());
    assert!(!out_cancel.exists());

    // 3. Tight OutputBytes budget stops before writing and reports non-Complete.
    let mut tight_limits = task_budget(&[]).unwrap().limits().clone();
    tight_limits.output_bytes = 32;
    let mut b_tight = Budget::new(tight_limits);
    let out_tight = work.0.join("out_tight");
    let m_tight = engine
        .export_source_tree(slice::from_ref(&snap), &req_trav, &out_tight, &mut b_tight)
        .expect("tight budget export");
    assert!(!matches!(
        m_tight.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(!out_tight.join("sources/safe/Ok.java").exists());

    // 4. Pre-existing target file on disk is never overwritten and causes FailedIo / Failed execution.
    let mut b_io = task_budget(&[]).expect("budget");
    let out_existing = work.0.join("out_existing");
    fs::create_dir_all(out_existing.join("sources/safe")).unwrap();
    fs::write(out_existing.join("sources/safe/Ok.java"), b"sentinel").unwrap();
    let m_io = engine
        .export_source_tree(slice::from_ref(&snap), &req_trav, &out_existing, &mut b_io)
        .expect("existing file export");
    assert!(matches!(m_io.execution, ExecutionReport::Failed { .. }));
    assert_eq!(
        fs::read(out_existing.join("sources/safe/Ok.java")).unwrap(),
        b"sentinel"
    );
    assert!(matches!(
        m_io.units[0].outcome,
        SourceUnitOutcome::FailedIo { .. }
    ));
}

#[test]
fn proved_nested_class_folding_and_non_bmp_names_deliver_without_duplicate_files() {
    let work = TempDir::new("fold");
    // 1. Proved nested static member class folds cleanly into its enclosing owner unit.
    let src = work.0.join("FoldOuter.java");
    fs::write(
        &src,
        "public class FoldOuter {\n    public static class FoldInner {\n        public int value() { return 7; }\n    }\n    public int use() { return new FoldInner().value(); }\n}\n",
    )
    .expect("write FoldOuter.java");
    let out = Command::new("javac")
        .args(["--release", "8", "-d"])
        .arg(&work.0)
        .arg(&src)
        .output()
        .expect("javac FoldOuter");
    assert!(
        out.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let outer_bytes = fs::read(work.0.join("FoldOuter.class")).expect("read FoldOuter");
    let inner_bytes = fs::read(work.0.join("FoldOuter$FoldInner.class")).expect("read FoldInner");
    // Put inner before outer in ZIP to prove deterministic ordering places owner first.
    let fold_jar = store_zip(&[
        ("FoldOuter$FoldInner.class", &inner_bytes),
        ("FoldOuter.class", &outer_bytes),
    ]);

    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("budget");
    let snap = engine
        .open(ArtifactInput::bytes(fold_jar), &mut budget)
        .expect("open fold jar");
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let out_dir = work.0.join("folded_out");
    let manifest = engine
        .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
        .expect("export folded jar");
    assert!(
        matches!(manifest.execution, ExecutionReport::Complete { .. }),
        "folded exec={:?} diags={:?} units={:?}",
        manifest.execution,
        manifest.diagnostics,
        manifest
            .units
            .iter()
            .map(|u| (&u.relative_path, &u.outcome))
            .collect::<Vec<_>>()
    );
    assert_eq!(manifest.units.len(), 2);
    let folded_children: Vec<_> = manifest
        .units
        .iter()
        .filter(|u| matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. }))
        .collect();
    assert_eq!(
        folded_children.len(),
        1,
        "expected FoldOuter$FoldInner to fold into FoldOuter: {:#?}",
        manifest.units
    );
    let SourceUnitOutcome::FoldedIntoOwner { owner, owner_path } = &folded_children[0].outcome
    else {
        unreachable!();
    };
    assert_eq!(owner_path, "sources/FoldOuter.java");
    assert!(out_dir.join("sources/FoldOuter.java").is_file());
    assert!(!out_dir.join("sources/FoldOuter$FoldInner.java").exists());
    let owner_unit = manifest
        .units
        .iter()
        .find(|u| &u.definition == owner)
        .expect("owner unit in manifest");
    assert!(
        owner_unit
            .folded_definitions
            .contains(&folded_children[0].definition)
    );

    // Give the larger archive exactly the method-body budget consumed by the owner and child.
    let stopper = compile_java8(
        &work.0,
        "Stopper.java",
        "public class Stopper { public int value() { return 24; } }",
    );
    let stopped_jar = store_zip(&[
        ("FoldOuter$FoldInner.class", &inner_bytes),
        ("FoldOuter.class", &outer_bytes),
        ("Stopper.class", &stopper),
    ]);
    let mut limits = budget.limits().clone();
    limits.method_bodies = manifest.usage.method_bodies;
    let mut limited = Budget::new(limits);
    let stopped_snap = engine
        .open(ArtifactInput::bytes(stopped_jar), &mut limited)
        .expect("open jar with Stopper");
    let stopped_req = SourceTreeRequest {
        environment: default_env(&stopped_snap, EnvironmentPolicy::PlainJar),
        ..req
    };
    let stopped_out = work.0.join("stopped_out");
    let stopped = engine
        .export_source_tree(
            slice::from_ref(&stopped_snap),
            &stopped_req,
            &stopped_out,
            &mut limited,
        )
        .expect("export jar with limited method bodies");
    let [owner, stopper, child] = stopped.units.as_slice() else {
        panic!("expected one unit per physical class");
    };
    assert_eq!(owner.outcome, SourceUnitOutcome::Written);
    assert_eq!(
        owner.relative_path.as_deref(),
        Some("sources/FoldOuter.java")
    );
    let owner_text = fs::read_to_string(stopped_out.join("sources/FoldOuter.java")).unwrap();
    assert!(owner_text.contains("class FoldInner"));
    assert_eq!(owner.folded_definitions, slice::from_ref(&child.definition));
    assert_eq!(stopper.declared_class.raw().0, b"Stopper");
    assert_eq!(child.declared_class.raw().0, b"FoldOuter$FoldInner");
    assert!(matches!(
        stopper.class_execution,
        Some(ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::MethodBodies
            },
            ..
        })
    ));
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::MethodBodies
            },
            ..
        }
    ));
    assert_eq!(
        child.outcome,
        SourceUnitOutcome::FoldedIntoOwner {
            owner: owner.definition.clone(),
            owner_path: "sources/FoldOuter.java".to_owned(),
        }
    );
    assert_eq!(child.relative_path, owner.relative_path);
    assert!(
        !stopped_out
            .join("sources/FoldOuter$FoldInner.java")
            .exists()
    );

    // 2. Non-BMP MUTF-8 class names (`p/𐐀Outer`) decode cleanly to valid Unicode paths.
    let non_bmp_jar = include_bytes!("fixtures/s1-raw-member-paths/simple/input.jar");
    let mut b2 = task_budget(&[]).expect("budget");
    let snap2 = engine
        .open(ArtifactInput::bytes(non_bmp_jar.to_vec()), &mut b2)
        .expect("open non-bmp jar");
    let req2 = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap2, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let non_bmp_out = work.0.join("non_bmp_out");
    let m2 = engine
        .export_source_tree(slice::from_ref(&snap2), &req2, &non_bmp_out, &mut b2)
        .expect("export non-bmp jar");
    assert!(matches!(m2.execution, ExecutionReport::Complete { .. }));
    assert!(m2.units.iter().any(|u| {
        u.relative_path.as_deref() == Some("sources/p/𐐀Outer.java")
            && u.outcome == SourceUnitOutcome::Written
    }));
}

#[test]
fn parallel_source_tree_matches_serial_and_rejects_zero_workers() {
    let work = TempDir::new("jvb-parallel-parity");
    let engine = Engine::new();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/s1-raw-member-paths/simple/input.jar");

    let mut b_zero = bulk_budget(&[]).expect("bulk budget");
    let snap_zero = engine
        .open(ArtifactInput::Path(fixture.clone()), &mut b_zero)
        .expect("open jar");
    let req_zero = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap_zero, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 0,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let err = engine
        .export_source_tree(
            slice::from_ref(&snap_zero),
            &req_zero,
            &work.0.join("zero_out"),
            &mut b_zero,
        )
        .expect_err("workers == 0 must be refused");
    assert!(
        err.to_string().contains("source_tree_invalid_workers"),
        "unexpected error: {err}"
    );

    let mut b1 = bulk_budget(&[]).expect("bulk budget");
    let snap1 = engine
        .open(ArtifactInput::Path(fixture.clone()), &mut b1)
        .expect("open jar");
    let req1 = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap1, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let out1 = work.0.join("serial_out");
    let m1 = engine
        .export_source_tree(slice::from_ref(&snap1), &req1, &out1, &mut b1)
        .expect("serial export");
    assert!(matches!(m1.execution, ExecutionReport::Complete { .. }));

    let mut b4 = bulk_budget(&[]).expect("bulk budget");
    let snap4 = engine
        .open(ArtifactInput::Path(fixture), &mut b4)
        .expect("open jar");
    let req4 = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap4, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 4,
        class_limits: None,
        style: EmissionStyle::Ergonomic,
    };
    let out4 = work.0.join("parallel_out");
    let m4 = engine
        .export_source_tree(slice::from_ref(&snap4), &req4, &out4, &mut b4)
        .expect("parallel export");
    assert!(matches!(m4.execution, ExecutionReport::Complete { .. }));
    assert_eq!(m1.units.len(), m4.units.len());
    for (u1, u4) in m1.units.iter().zip(m4.units.iter()) {
        assert_eq!(u1.definition, u4.definition);
        assert_eq!(u1.relative_path, u4.relative_path);
        assert_eq!(u1.outcome, u4.outcome);
        assert_eq!(u1.text_digest, u4.text_digest);
        assert_eq!(u1.bytes_written, u4.bytes_written);
        assert_eq!(u1.folded_definitions, u4.folded_definitions);
        if let Some(rel) = u1.relative_path.as_deref()
            && u1.outcome == SourceUnitOutcome::Written
        {
            assert_eq!(
                fs::read(out1.join(rel)).unwrap(),
                fs::read(out4.join(rel)).unwrap(),
                "file bytes must match between workers=1 and workers=4 for {rel}"
            );
        }
    }
}

#[test]
fn copy_resources_usage_accounts_accurately_across_worker_and_ledger_modes() {
    let work = TempDir::new("jvb-copy-resources-ledger");
    let build = work.0.join("build");
    fs::create_dir_all(&build).expect("create build dir");

    let alpha_bytes = compile_java8(
        &build,
        "p/Alpha.java",
        "package p;\npublic class Alpha {\n    public int add(int a, int b) { return a + b; }\n}\n",
    );
    let beta_bytes = compile_java8(
        &build,
        "p/Beta.java",
        "package p;\npublic class Beta {\n    public int mul(int a, int b) { return a * b; }\n}\n",
    );
    let prop_bytes = b"service.name=jarde-ledger-check\nmode=strict\n";
    let note_bytes = b"resource payload accounting verification bytes 0123456789abcdef\n";
    let expected_resource_bytes = (prop_bytes.len() + note_bytes.len()) as u64;

    let jar = store_zip(&[
        ("p/Alpha.class", &alpha_bytes),
        ("p/Beta.class", &beta_bytes),
        ("META-INF/app.properties", prop_bytes),
        ("config/note.txt", note_bytes),
    ]);

    let engine = Engine::new();
    let per_class = task_limits(&[]).expect("task limits");

    // Cover all four `(workers == 1 vs > 1) x (owns_ledger == true vs false)` combinations,
    // plus an extra FactsCache-attached parallel case verifying O(1) root resource reads.
    #[derive(Clone, Copy)]
    struct Mode {
        label: &'static str,
        workers: usize,
        with_class_limits: bool,
        attach_external_ledger: bool,
        attach_facts_cache: bool,
    }

    let modes = [
        Mode {
            label: "w1_owns_ledger_true",
            workers: 1,
            with_class_limits: true,
            attach_external_ledger: false,
            attach_facts_cache: false,
        },
        Mode {
            label: "w2_owns_ledger_true",
            workers: 2,
            with_class_limits: true,
            attach_external_ledger: false,
            attach_facts_cache: false,
        },
        Mode {
            label: "w1_owns_ledger_false_no_ledger",
            workers: 1,
            with_class_limits: false,
            attach_external_ledger: false,
            attach_facts_cache: false,
        },
        Mode {
            label: "w1_owns_ledger_false_external_ledger",
            workers: 1,
            with_class_limits: true,
            attach_external_ledger: true,
            attach_facts_cache: false,
        },
        Mode {
            label: "w2_owns_ledger_false_external_ledger",
            workers: 2,
            with_class_limits: true,
            attach_external_ledger: true,
            attach_facts_cache: false,
        },
        Mode {
            label: "w2_owns_ledger_true_facts_cache",
            workers: 2,
            with_class_limits: true,
            attach_external_ledger: false,
            attach_facts_cache: true,
        },
    ];

    fn execution_usage(execution: &ExecutionReport) -> &UsageSnapshot {
        match execution {
            ExecutionReport::Complete { usage }
            | ExecutionReport::Partial { usage, .. }
            | ExecutionReport::Cancelled { usage }
            | ExecutionReport::Failed { usage, .. } => usage,
        }
    }

    for mode in modes {
        let run = |copy_resources: bool, tag: &str| -> SourceTreeManifest {
            let mut budget = bulk_budget(&[]).expect("bulk budget");
            if mode.attach_facts_cache {
                budget = budget.with_facts_cache(FactsCache::current(BULK_FACTS_CAPACITY));
            }
            let snap = engine
                .open(ArtifactInput::bytes(jar.clone()), &mut budget)
                .expect("open jar");
            if mode.attach_external_ledger {
                let external = OperationLedger::new_isolated(&budget);
                budget.with_ledger(external, UsageOwner::Discovery);
            }
            let req = SourceTreeRequest {
                source_target: SourceTarget::JAVA_8,
                environment: default_env(&snap, EnvironmentPolicy::PlainJar),
                copy_resources,
                path_policy: SourceTreePathPolicy::DisambiguatePhysical,
                workers: mode.workers,
                class_limits: mode.with_class_limits.then(|| per_class.clone()),
                style: EmissionStyle::Ergonomic,
            };
            let out_dir = work.0.join(format!("{}_{}", mode.label, tag));
            let manifest = engine
                .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
                .expect("export_source_tree");
            assert!(
                matches!(manifest.execution, ExecutionReport::Complete { .. }),
                "{} ({tag}): expected Complete, got {:?}",
                mode.label,
                manifest.execution
            );
            assert_eq!(
                manifest.usage.output_bytes,
                execution_usage(&manifest.execution).output_bytes,
                "{} ({tag}): manifest.usage and execution.usage must match",
                mode.label
            );
            manifest
        };

        let without = run(false, "no_res");
        let with = run(true, "with_res");

        let copied_total: u64 = with
            .resources
            .iter()
            .filter(|r| r.outcome == ResourceDeliveryOutcome::Copied)
            .map(|r| r.bytes_written)
            .sum();
        assert_eq!(
            copied_total, expected_resource_bytes,
            "{}: copied resource bytes mismatch",
            mode.label
        );
        // Each copied resource is charged once as `CallerOutput` inside `snapshot.read_entry`
        // AND once by `charge_output_bytes` before writing the file to `output_dir`, so total
        // `output_bytes` increases by `2 * expected_resource_bytes` across every worker/ledger mode.
        let without_usage = execution_usage(&without.execution);
        let with_usage = execution_usage(&with.execution);
        assert_eq!(
            with_usage
                .output_bytes
                .saturating_sub(without_usage.output_bytes),
            expected_resource_bytes * 2,
            "{}: execution.usage.output_bytes did not include resource-copy charges (without={}, with={})",
            mode.label,
            without_usage.output_bytes,
            with_usage.output_bytes
        );
        assert_eq!(
            with_usage
                .entry_bytes
                .saturating_sub(without_usage.entry_bytes),
            expected_resource_bytes,
            "{}: execution.usage.entry_bytes did not include resource-copy charges",
            mode.label
        );
    }
}

fn minimal_pad_class(internal_name: &[u8]) -> Vec<u8> {
    let object = b"java/lang/Object";
    let mut pool = Vec::new();
    pool.push(1_u8);
    pool.extend_from_slice(
        &u16::try_from(internal_name.len())
            .expect("name len fits u16")
            .to_be_bytes(),
    );
    pool.extend_from_slice(internal_name);
    pool.extend_from_slice(&[7, 0, 1]);
    pool.push(1_u8);
    pool.extend_from_slice(
        &u16::try_from(object.len())
            .expect("object len fits u16")
            .to_be_bytes(),
    );
    pool.extend_from_slice(object);
    pool.extend_from_slice(&[7, 0, 3]);

    let mut bytes = 0xcafebabe_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&52_u16.to_be_bytes());
    bytes.extend_from_slice(&5_u16.to_be_bytes());
    bytes.extend_from_slice(&pool);
    bytes.extend_from_slice(&0x0021_u16.to_be_bytes());
    bytes.extend_from_slice(&2_u16.to_be_bytes());
    bytes.extend_from_slice(&4_u16.to_be_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0_u16.to_be_bytes());
    }
    bytes
}

#[test]
fn declaration_references_with_read_mode_matches_direct_and_skips_root_scans() {
    let work = TempDir::new("jvb-decl-ref-read-mode");
    let build = work.0.join("build");
    fs::create_dir_all(&build).expect("create build dir");

    let caller_bytes = compile_java8(
        &build,
        "p/Caller.java",
        "package p;\nclass Callee {\n    static int ping(int x) { return x + 1; }\n}\npublic class Caller {\n    public int run(int x) { return Callee.ping(x); }\n}\n",
    );
    let target_bytes = fs::read(build.join("p/Callee.class")).expect("read Callee.class");

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..16 {
        let name = format!("p/Pad{i:02}");
        entries.push((format!("{name}.class"), minimal_pad_class(name.as_bytes())));
    }
    entries.push(("p/Callee.class".to_owned(), target_bytes));
    entries.push(("p/Caller.class".to_owned(), caller_bytes));
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    let mut open_b = bulk_budget(&[]).expect("bulk budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar), &mut open_b)
        .expect("open jar");
    let decls = engine
        .list_class_declarations(&snap, &PhysicalScope::SnapshotAll, &mut open_b)
        .expect("list declarations");
    let callee_def = decls
        .items
        .iter()
        .find(|item| item.declaration.this_class.raw().0 == b"p/Callee")
        .expect("Callee declaration")
        .definition
        .clone();

    let env_req = default_env(&snap, EnvironmentPolicy::PlainJar);
    let env = env_req
        .build(slice::from_ref(&snap))
        .expect("build environment");
    let query = jarde_jvm::resolver::DeclarationRefQuery {
        environment: env,
        declaration: jarde_jvm::resolver::ResolvedMemberRef {
            loader: LoaderId("app".to_owned()),
            definition: callee_def,
            member: SymbolRef::Method {
                owner: JvmBytes(b"p/Callee".to_vec()),
                name: JvmBytes(b"ping".to_vec()),
                descriptor: JvmBytes(b"(I)I".to_vec()),
            },
        },
        scope: PhysicalScope::SnapshotAll,
        consumers: ConsumerSchema::new(
            1,
            [
                ConsumerKind::Invocation,
                ConsumerKind::Constant,
                ConsumerKind::Bootstrap,
            ],
        ),
        max_items: 0,
    };

    let store = FactsCache::current(BULK_FACTS_CAPACITY);
    let root = ContainerOrigin {
        snapshot: snap.id().clone(),
        root_container: ContainerId("root".into()),
        steps: Vec::new(),
    };
    let mut warm_setup = bulk_budget(&[])
        .expect("budget")
        .with_facts_cache(store.clone());
    let _ = snap
        .container_candidates(&root, b"p/Callee.class", &mut warm_setup)
        .expect("warm root container");

    let mut direct_b = bulk_budget(&[]).expect("direct budget");
    let direct = jarde_jvm::declaration_references_with_read_mode(
        slice::from_ref(&snap),
        &query,
        jarde_query::xref::EntryReadMode::Direct,
        &mut direct_b,
    )
    .expect("direct declaration_references");

    let mut off_retained_b = bulk_budget(&[]).expect("off retained budget");
    let off_retained = jarde_jvm::declaration_references_with_read_mode(
        slice::from_ref(&snap),
        &query,
        jarde_query::xref::EntryReadMode::RetainedRoot,
        &mut off_retained_b,
    )
    .expect("off retained declaration_references");

    let mut zero_ae = task_limits(&[]).expect("task limits");
    zero_ae.archive_entries = 0;
    let mut warm_retained_b = Budget::new(zero_ae).with_facts_cache(store.clone());
    let warm_retained = jarde_jvm::declaration_references_with_read_mode(
        slice::from_ref(&snap),
        &query,
        jarde_query::xref::EntryReadMode::RetainedRoot,
        &mut warm_retained_b,
    )
    .expect("warm retained declaration_references succeeds with 0 archive_entries");

    assert_eq!(direct.items.len(), 1);
    assert_eq!(warm_retained.items, direct.items);
    assert_eq!(warm_retained.coverage, direct.coverage);
    assert_eq!(warm_retained.diagnostics, direct.diagnostics);
    assert_eq!(
        warm_retained.unresolved_candidates,
        direct.unresolved_candidates
    );
    assert_eq!(warm_retained.has_more, direct.has_more);
    assert_eq!(off_retained.items, direct.items);
    assert_eq!(off_retained.coverage, direct.coverage);
    assert_eq!(off_retained.diagnostics, direct.diagnostics);
    assert_eq!(warm_retained_b.usage().archive_entries, 0);
    // With cache OFF, `RetainedRoot` still scans the root directly, while single-pass per-unit
    // materialization shares one unit read across `Code` and `Bootstrap` instead of repeating
    // the read per consumer as `Direct` does.
    assert!(off_retained_b.usage().archive_entries > 0);
    assert!(
        off_retained_b.usage().archive_entries < direct_b.usage().archive_entries,
        "expected RetainedRoot single-pass unit sharing to charge fewer archive_entries than Direct (off_retained={}, direct={})",
        off_retained_b.usage().archive_entries,
        direct_b.usage().archive_entries
    );
    assert!(direct_b.usage().archive_entries > 150);
}

#[test]
fn large_root_jar_anonymous_folding_avoids_archive_entries_overflow() {
    let work = TempDir::new("jvb-large-root-anon-fold");
    let build = work.0.join("build");
    fs::create_dir_all(&build).expect("create build dir");

    let host_bytes = compile_java8(
        &build,
        "p/AnonHost.java",
        "package p;\npublic class AnonHost {\n    public Runnable make() {\n        return new Runnable() {\n            @Override public void run() {}\n        };\n    }\n}\n",
    );
    let anon_bytes = fs::read(build.join("p/AnonHost$1.class")).expect("read AnonHost$1.class");

    // 420 filler classes + 2 real classes = 422 entries; a linear O(N^2) owner XRef scan would
    // require 422 + 422*423/2 = 89,675 > 65,536 (`task_limits.archive_entries`) and fail folding.
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(422);
    for i in 0..420 {
        let name = format!("p/Pad{i:03}");
        entries.push((format!("{name}.class"), minimal_pad_class(name.as_bytes())));
    }
    entries.push(("p/AnonHost.class".to_owned(), host_bytes));
    entries.push(("p/AnonHost$1.class".to_owned(), anon_bytes));
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    let mut budget = bulk_budget(&[])
        .expect("bulk budget")
        .with_facts_cache(FactsCache::current(BULK_FACTS_CAPACITY));
    let snap = engine
        .open(ArtifactInput::bytes(jar), &mut budget)
        .expect("open large jar");

    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 2,
        class_limits: Some(task_limits(&[]).expect("task limits")),
        style: EmissionStyle::Ergonomic,
    };
    let out_dir = work.0.join("out");
    let manifest = engine
        .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
        .expect("export_source_tree");

    assert!(
        matches!(manifest.execution, ExecutionReport::Complete { .. }),
        "expected Complete manifest, got {:?}; diags={:?}",
        manifest.execution,
        manifest.diagnostics
    );
    let ae_diags: Vec<_> = manifest
        .diagnostics
        .iter()
        .filter(|d| d.code == "budget_exceeded_archive_entries")
        .collect();
    assert!(
        ae_diags.is_empty(),
        "expected 0 budget_exceeded_archive_entries diagnostics, got {ae_diags:?}"
    );
    let host_unit = manifest
        .units
        .iter()
        .find(|u| u.declared_class.raw().0 == b"p/AnonHost")
        .expect("AnonHost unit");
    let anon_unit = manifest
        .units
        .iter()
        .find(|u| u.declared_class.raw().0 == b"p/AnonHost$1")
        .expect("AnonHost$1 unit");
    assert_eq!(host_unit.outcome, SourceUnitOutcome::Written);
    assert_eq!(
        anon_unit.outcome,
        SourceUnitOutcome::FoldedIntoOwner {
            owner: host_unit.definition.clone(),
            owner_path: "sources/p/AnonHost.java".to_owned(),
        }
    );
    assert!(
        !out_dir.join("sources/p/AnonHost$1.java").exists(),
        "folded anonymous class must not emit a separate file"
    );
}

#[test]
fn folding_fixtures_match_between_serial_parallel_and_unprefiltered_class_source() {
    let work = TempDir::new("om3-folding-parity");
    let build = work.0.join("build");
    fs::create_dir_all(&build).expect("create build dir");

    // 1. Anonymous interface class
    let _ = compile_java8(
        &build,
        "fold/AnonHost.java",
        "package fold;\npublic class AnonHost {\n    public Runnable make() {\n        return new Runnable() {\n            public void run() {}\n        };\n    }\n}\n",
    );
    // 2. Enum with constant-specific class bodies
    let _ = compile_java8(
        &build,
        "fold/CalcOp.java",
        "package fold;\npublic enum CalcOp {\n    ADD { public int apply(int a, int b) { return a + b; } },\n    SUB { public int apply(int a, int b) { return a - b; } };\n    public abstract int apply(int a, int b);\n}\n",
    );
    // 3. Member inner class (non-static inner with capture + private field access bridge)
    //    and separate static nested member class + outer-super bridge fixture.
    let _ = compile_java8(
        &build,
        "fold/MemberOuter.java",
        "package fold;\npublic class MemberOuter {\n    private int secret = 7;\n    public class Inner {\n        public int reveal() { return secret; }\n    }\n    public Inner make() { return new Inner(); }\n}\n",
    );
    let _ = compile_java8(
        &build,
        "fold/StaticOuter.java",
        "package fold;\npublic class StaticOuter {\n    public static class Helper {\n        public int bump(int x) { return x + 1; }\n    }\n    public int use(int x) { return new Helper().bump(x); }\n}\n",
    );
    // 4. Covariant return bridge method (package-private base + public subclass in one javac unit)
    let _ = compile_java8(
        &build,
        "fold/BridgeSub.java",
        "package fold;\nclass BridgeBase {\n    public Number value() { return 0; }\n}\npublic class BridgeSub extends BridgeBase {\n    public Integer value() { return 42; }\n}\n",
    );

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in fs::read_dir(build.join("fold")).expect("read fold classes") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = format!(
                "fold/{}",
                path.file_name().expect("file name").to_string_lossy()
            );
            entries.push((name, fs::read(&path).expect("read class")));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for i in 0..32 {
        let name = format!("pad/Pad{i:02}");
        entries.push((format!("{name}.class"), minimal_pad_class(name.as_bytes())));
    }
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    let run_tree = |workers: usize, tag: &str| -> (SourceTreeManifest, PathBuf) {
        let mut budget = bulk_budget(&[])
            .expect("bulk budget")
            .with_facts_cache(FactsCache::current(BULK_FACTS_CAPACITY));
        let snap = engine
            .open(ArtifactInput::bytes(jar.clone()), &mut budget)
            .expect("open jar");
        let req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_8,
            environment: default_env(&snap, EnvironmentPolicy::PlainJar),
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers,
            class_limits: Some(task_limits(&[]).expect("task limits")),
            style: EmissionStyle::Canonical,
        };
        let out_dir = work.0.join(tag);
        let manifest = engine
            .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
            .expect("export_source_tree");
        (manifest, out_dir)
    };

    let (m1, out1) = run_tree(1, "tree_w1");
    let (m4, out4) = run_tree(4, "tree_w4");
    assert!(
        matches!(m1.execution, ExecutionReport::Complete { .. }),
        "w1 execution={:?} diags={:?}",
        m1.execution,
        m1.diagnostics
    );
    assert!(
        matches!(m4.execution, ExecutionReport::Complete { .. }),
        "w4 execution={:?} diags={:?}",
        m4.execution,
        m4.diagnostics
    );
    assert_eq!(m1.units.len(), m4.units.len());

    // Confirm real folding happened across anonymous, enum constant body, and member inner fixtures.
    let folded_names: Vec<String> = m1
        .units
        .iter()
        .filter(|u| matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. }))
        .map(|u| String::from_utf8_lossy(&u.declared_class.raw().0).into_owned())
        .collect();
    assert!(
        folded_names.iter().any(|n| n == "fold/AnonHost$1"),
        "expected AnonHost$1 to fold: {folded_names:?}"
    );
    assert!(
        folded_names.iter().any(|n| n == "fold/MemberOuter$Inner"),
        "expected MemberOuter$Inner to fold: {folded_names:?}"
    );
    assert!(
        folded_names.iter().any(|n| n == "fold/StaticOuter$Helper"),
        "expected StaticOuter$Helper to fold: {folded_names:?}"
    );
    assert!(
        folded_names.iter().any(|n| n == "fold/CalcOp$1")
            && folded_names.iter().any(|n| n == "fold/CalcOp$2"),
        "expected top-level CalcOp$1 and CalcOp$2 to fold: {folded_names:?}"
    );
    let calc_op_text =
        fs::read_to_string(out1.join("sources/fold/CalcOp.java")).expect("read CalcOp.java");
    assert!(
        calc_op_text.contains("ADD {") && calc_op_text.contains("SUB {"),
        "expected CalcOp enum constant bodies to project:\n{calc_op_text}"
    );

    // 1. workers=1 vs workers=4 byte-for-byte parity on all units and files.
    for (u1, u4) in m1.units.iter().zip(m4.units.iter()) {
        assert_eq!(u1.definition, u4.definition);
        assert_eq!(u1.relative_path, u4.relative_path);
        assert_eq!(u1.outcome, u4.outcome);
        assert_eq!(u1.text_digest, u4.text_digest);
        assert_eq!(u1.bytes_written, u4.bytes_written);
        assert_eq!(u1.folded_definitions, u4.folded_definitions);
        if u1.outcome == SourceUnitOutcome::Written
            && let Some(rel) = u1.relative_path.as_deref()
        {
            assert_eq!(
                fs::read(out1.join(rel)).expect("read w1 file"),
                fs::read(out4.join(rel)).expect("read w4 file"),
                "w1 vs w4 mismatch on {rel}"
            );
        }
    }

    // 2. Compare `export_source_tree` (using `CensusBloomIndex`) against standalone unprefiltered
    //    `Engine::class_source` (`census_bloom = None`) for every written `fold/*` owner class.
    let mut open_b = bulk_budget(&[]).expect("bulk budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar), &mut open_b)
        .expect("open jar for standalone comparison");
    for unit in m1.units.iter().filter(|u| {
        u.outcome == SourceUnitOutcome::Written && u.declared_class.raw().0.starts_with(b"fold/")
    }) {
        let mut cs_b = bulk_budget(&[]).expect("bulk budget");
        let req = ClassSourceRequest {
            source_target: SourceTarget::JAVA_8,
            class: ClassRef::Definition {
                definition: unit.definition.clone(),
            },
            environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        };
        let OperationOutcome::Performed(report) = engine
            .class_source(slice::from_ref(&snap), &req, &mut cs_b)
            .expect("standalone class_source")
        else {
            panic!("expected Performed for {:?}", unit.declared_class);
        };
        let rel = unit.relative_path.as_deref().expect("written path");
        let tree_text = fs::read_to_string(out1.join(rel)).expect("read tree file");
        assert_eq!(
            tree_text, report.text,
            "CensusBloomIndex-prefiltered export_source_tree drifted from unprefiltered Engine::class_source on {rel}"
        );
    }
}

#[test]
fn parallel_64_class_wave_preserves_budget_stop_reason_and_emits_zero_post_halt_path_diagnostics() {
    let work = TempDir::new("om3-wave-stop");
    let build = work.0.join("build");
    fs::create_dir_all(&build).expect("create build dir");

    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(64);
    for i in 0..60 {
        let name = format!("wave/Class{i:02}");
        let src = format!(
            "package wave;\npublic class Class{i:02} {{\n    public int a(int x) {{ return x + {i}; }}\n    public int b(int x) {{ return x * 2 + {i}; }}\n}}\n"
        );
        let bytes = compile_java8(&build, &format!("{name}.java"), &src);
        entries.push((format!("{name}.class"), bytes));
    }
    // Place colliding duplicates of slots 56..59 at slots 60..63 INSIDE the exact same 64-class
    // parallel chunk (`workers = 8` -> `chunk_size = 64`), keeping slots 0..55 uniquely bound.
    // Under `RefuseCollision`, none of these post-halt tail entries may emit
    // `source_tree_path_collision` or `source_tree_duplicate_path` once an earlier class in the
    // same 64-class chunk halts on a global budget stop!
    for i in 56..60 {
        let dup_bytes = entries[i].1.clone();
        entries.push((format!("wave/Class{i:02}.class"), dup_bytes));
    }
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    // Run across multiple tight MethodBodies thresholds with `workers = 8` (`chunk_size = 64`,
    // putting 64 classes in a single parallel wave) so worker completion order varies while
    // verifying `BudgetExceeded { MethodBodies }` is NEVER masked as `Cancelled`.
    for (run_idx, method_body_limit) in [3u64, 9, 18, 30].into_iter().enumerate() {
        let mut limits = bulk_budget(&[]).expect("bulk budget").limits().clone();
        limits.method_bodies = method_body_limit;
        let mut budget =
            Budget::new(limits).with_facts_cache(FactsCache::current(BULK_FACTS_CAPACITY));
        let snap = engine
            .open(ArtifactInput::bytes(jar.clone()), &mut budget)
            .expect("open wave jar");
        let req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_8,
            environment: default_env(&snap, EnvironmentPolicy::PlainJar),
            copy_resources: false,
            path_policy: SourceTreePathPolicy::RefuseCollision,
            workers: 8,
            class_limits: None,
            style: EmissionStyle::Ergonomic,
        };
        let out_dir = work.0.join(format!("wave_stop_{run_idx}"));
        let manifest = engine
            .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
            .expect("export wave jar");

        assert!(
            matches!(
                manifest.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::MethodBodies
                    },
                    ..
                }
            ),
            "run {run_idx} (limit={method_body_limit}): global MethodBodies exhaustion must NEVER be masked as Cancelled; got {:?}; diags={:?}",
            manifest.execution,
            manifest.diagnostics
        );

        let first_stopped = manifest
            .units
            .iter()
            .position(|u| u.outcome == SourceUnitOutcome::Stopped)
            .expect("at least one Stopped unit");
        assert!(
            manifest.units[first_stopped + 1..]
                .iter()
                .all(|u| u.outcome == SourceUnitOutcome::Unprocessed),
            "all units after first Stopped unit must be Unprocessed"
        );

        // Zero collision/unsafe/duplicate diagnostics emitted for the post-halt duplicate tail.
        let path_diags: Vec<_> = manifest
            .diagnostics
            .iter()
            .filter(|d| {
                matches!(
                    d.code.as_str(),
                    "source_tree_path_collision"
                        | "source_tree_duplicate_path"
                        | "source_tree_unsafe_path"
                )
            })
            .collect();
        assert!(
            path_diags.is_empty(),
            "post-halt tail entries must emit ZERO path/collision diagnostics, got {path_diags:?}"
        );
    }

    // R2.2 precedence check: colliding entry under `RefuseCollision` paired with tight local
    // `class_limits` so speculative recovery stops locally STILL yields `SkippedCollision`.
    let dup_jar = store_zip(&[
        ("wave/Class00.class", &entries[0].1),
        ("wave/Class00.class", &entries[0].1),
    ]);
    let mut b_prec = bulk_budget(&[])
        .expect("bulk budget")
        .with_facts_cache(FactsCache::current(BULK_FACTS_CAPACITY));
    let snap_prec = engine
        .open(ArtifactInput::bytes(dup_jar), &mut b_prec)
        .expect("open dup jar");
    let mut tiny_local = task_limits(&[]).expect("task limits");
    tiny_local.method_bodies = 1;
    let req_prec = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap_prec, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::RefuseCollision,
        workers: 2,
        class_limits: Some(tiny_local),
        style: EmissionStyle::Ergonomic,
    };
    let out_prec = work.0.join("r22_precedence");
    let m_prec = engine
        .export_source_tree(
            slice::from_ref(&snap_prec),
            &req_prec,
            &out_prec,
            &mut b_prec,
        )
        .expect("export dup jar with tight local class_limits");
    assert!(
        matches!(
            m_prec.units[1].outcome,
            SourceUnitOutcome::SkippedCollision { .. }
        ),
        "R2.2: colliding path must retain SkippedCollision precedence over local speculative stop, got {:?}",
        m_prec.units[1].outcome
    );
}

#[test]
fn public_class_source_keeps_direct_read_mode_on_warm_store() {
    let work = TempDir::new("om3-public-class-source-direct");
    let build = work.0.join("build");
    fs::create_dir_all(&build).expect("create build dir");

    let host_bytes = compile_java8(
        &build,
        "p/AnonHost.java",
        "package p;\npublic class AnonHost {\n    public Runnable make() {\n        return new Runnable() {\n            @Override public void run() {}\n        };\n    }\n}\n",
    );
    let anon_bytes = fs::read(build.join("p/AnonHost$1.class")).expect("read AnonHost$1.class");

    // 40 filler classes + 2 real classes = 42 entries: Direct owner census walks O(N^2) entries
    // (~900+), whereas a leaked RetainedRoot read mode drops archive_entries to ~O(N) or 0.
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(42);
    for i in 0..40 {
        let name = format!("p/Pad{i:03}");
        entries.push((format!("{name}.class"), minimal_pad_class(name.as_bytes())));
    }
    entries.push(("p/AnonHost.class".to_owned(), host_bytes));
    entries.push(("p/AnonHost$1.class".to_owned(), anon_bytes));
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    let mut setup_budget = bulk_budget(&[]).expect("setup budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar), &mut setup_budget)
        .expect("open jar");
    let decls = engine
        .list_class_declarations(&snap, &PhysicalScope::SnapshotAll, &mut setup_budget)
        .expect("list declarations");
    let host_def = decls
        .items
        .iter()
        .find(|d| d.declaration.this_class.raw().0 == b"p/AnonHost")
        .expect("AnonHost declaration")
        .definition
        .clone();

    let req = ClassSourceRequest {
        class: ClassRef::Definition {
            definition: host_def,
        },
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        source_target: SourceTarget::JAVA_8,
    };

    // Warm root container facts in a retained store (without caching definition reads).
    let store = FactsCache::current(BULK_FACTS_CAPACITY);
    let root = jarde_reader::model::ContainerOrigin {
        snapshot: snap.id().clone(),
        root_container: jarde_reader::model::ContainerId("root".into()),
        steps: Vec::new(),
    };
    let mut warm_setup = bulk_budget(&[])
        .expect("warm setup budget")
        .with_facts_cache(store.clone());
    let _ = snap
        .container_candidates(&root, b"p/AnonHost.class", &mut warm_setup)
        .expect("warm root container");

    let mut cold_budget = bulk_budget(&[]).expect("cold budget");
    let cold_out = engine
        .class_source(slice::from_ref(&snap), &req, &mut cold_budget)
        .expect("cold public class_source");

    let store_for_tree = store.clone();
    let mut warm_budget = bulk_budget(&[])
        .expect("warm budget")
        .with_facts_cache(store);
    let warm_out = engine
        .class_source(slice::from_ref(&snap), &req, &mut warm_budget)
        .expect("warm public class_source");

    let OperationOutcome::Performed(cold_report) = cold_out else {
        panic!("expected cold class_source Performed");
    };
    let OperationOutcome::Performed(warm_report) = warm_out else {
        panic!("expected warm class_source Performed");
    };
    assert_eq!(warm_report.text, cold_report.text);
    assert!(
        warm_report.text.contains("Runnable()") && warm_report.text.contains("public void run()"),
        "expected folded anonymous Runnable in public class_source output, got:\n{}",
        warm_report.text
    );
    // Public `Engine::class_source` may legitimately reuse `ContainerFacts` (`container_candidates`)
    // and `definition_read` entries from a warm `FactsCache`, while its folding owner census runs on
    // `ScanReadPolicy::WalkedLinear` — still independently validating all 42 root directory entries
    // (`archive_entries >= 42`) rather than leaking `EntryReadMode::RetainedRoot` (which collapses
    // root directory validation on a warm store to 0).
    let root_entry_count = 42_u64;
    assert!(
        warm_budget.usage().archive_entries >= root_entry_count,
        "public Engine::class_source on a warm store leaked RetainedRoot: archive_entries={} < root directory entry count {root_entry_count} (cold={})",
        warm_budget.usage().archive_entries,
        cold_budget.usage().archive_entries
    );
    assert!(
        cold_budget.usage().archive_entries >= warm_budget.usage().archive_entries,
        "expected cold archive_entries ({}) >= warm archive_entries ({})",
        cold_budget.usage().archive_entries,
        warm_budget.usage().archive_entries
    );

    // By contrast, `export_source_tree` uses `class_source_for_tree` (`EntryReadMode::RetainedRoot`
    // + `CensusBloomIndex`), so on the exact same warm store it avoids the O(N^2) Direct archive
    // walks altogether.
    let mut tree_budget = bulk_budget(&[])
        .expect("tree budget")
        .with_facts_cache(store_for_tree);
    let tree_req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).expect("task limits")),
        style: EmissionStyle::Ergonomic,
    };
    let out_dir = work.0.join("out_tree");
    let manifest = engine
        .export_source_tree(
            slice::from_ref(&snap),
            &tree_req,
            &out_dir,
            &mut tree_budget,
        )
        .expect("export_source_tree on warm store");
    assert!(matches!(
        manifest.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        tree_budget.usage().archive_entries < warm_budget.usage().archive_entries,
        "expected export_source_tree on warm store to charge fewer archive_entries than public class_source (tree={}, warm_class_source={})",
        tree_budget.usage().archive_entries,
        warm_budget.usage().archive_entries
    );
}

#[test]
fn top_level_seven_constant_body_enum_folds_all_subclasses_in_source_tree_and_recompiles() {
    let work = TempDir::new("top-level-enum-7-fold");
    let orig_dir = work.0.join("orig");
    fs::create_dir_all(&orig_dir).expect("create orig dir");

    let enum_src = r#"package p;
public enum SevenOps {
    ADD { @Override public int eval(int a, int b) { return a + b; } },
    SUB { @Override public int eval(int a, int b) { return a - b; } },
    MUL { @Override public int eval(int a, int b) { return a * b; } },
    DIV { @Override public int eval(int a, int b) { return a / b; } },
    MOD { @Override public int eval(int a, int b) { return a % b; } },
    MAX { @Override public int eval(int a, int b) { return a >= b ? a : b; } },
    MIN { @Override public int eval(int a, int b) { return a <= b ? a : b; } };

    public abstract int eval(int a, int b);
}
"#;
    let _ = compile_java8(&orig_dir, "p/SevenOps.java", enum_src);

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in fs::read_dir(orig_dir.join("p")).expect("read orig classes") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = format!(
                "p/{}",
                path.file_name().expect("file name").to_string_lossy()
            );
            entries.push((name, fs::read(&path).expect("read class")));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(entries.len(), 8, "expected SevenOps + 7 subclasses");
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    let mut budget = bulk_budget(&[]).expect("bulk budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar), &mut budget)
        .expect("open jar");
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::RefuseCollision,
        workers: 1,
        class_limits: Some(task_limits(&[]).expect("task limits")),
        style: EmissionStyle::Canonical,
    };
    let out_dir = work.0.join("exported");
    let manifest = engine
        .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
        .expect("export_source_tree");
    assert!(
        matches!(manifest.execution, ExecutionReport::Complete { .. }),
        "expected Complete manifest, got {:?}; diags={:?}",
        manifest.execution,
        manifest.diagnostics
    );

    let owner_unit = manifest
        .units
        .iter()
        .find(|u| u.declared_class.raw().0 == b"p/SevenOps")
        .expect("SevenOps unit");
    assert_eq!(owner_unit.outcome, SourceUnitOutcome::Written);
    assert_eq!(owner_unit.folded_definitions.len(), 7);

    for idx in 1..=7 {
        let expected_name = format!("p/SevenOps${idx}");
        let sub_unit = manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == expected_name.as_bytes())
            .unwrap_or_else(|| panic!("missing unit for {expected_name}"));
        assert_eq!(
            sub_unit.outcome,
            SourceUnitOutcome::FoldedIntoOwner {
                owner: owner_unit.definition.clone(),
                owner_path: "sources/p/SevenOps.java".to_owned(),
            },
            "expected {expected_name} to fold into SevenOps"
        );
        assert!(
            !out_dir
                .join(format!("sources/p/SevenOps${idx}.java"))
                .exists(),
            "folded {expected_name}.java must not exist on disk"
        );
    }

    let exported_java_files: Vec<_> = fs::read_dir(out_dir.join("sources/p"))
        .expect("read exported p dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(exported_java_files, vec!["SevenOps.java".to_owned()]);

    // Recompile the entire exported source tree with `javac --release 8` and compare runtime
    // behavior + reflection against the original compiled classes under `java -Xverify:all`.
    let recompiled_dir = work.0.join("recompiled");
    fs::create_dir_all(&recompiled_dir).expect("create recompiled dir");
    let javac_out = Command::new("javac")
        .args(["--release", "8", "-d"])
        .arg(&recompiled_dir)
        .arg(out_dir.join("sources/p/SevenOps.java"))
        .output()
        .expect("run javac on exported tree");
    assert!(
        javac_out.status.success(),
        "exported SevenOps.java failed to compile:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&javac_out.stderr),
        fs::read_to_string(out_dir.join("sources/p/SevenOps.java")).unwrap_or_default()
    );

    let driver_src = r#"package p;
public class Driver {
    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        sb.append(SevenOps.class.isEnum()).append('|');
        for (SevenOps op : SevenOps.values()) {
            sb.append(op.name()).append(':')
              .append(op.ordinal()).append(':')
              .append(op.eval(17, 5)).append(':')
              .append(op.getClass().getSuperclass() == SevenOps.class).append(';');
        }
        System.out.print(sb.toString());
    }
}
"#;
    let run_driver = |classes_dir: &std::path::Path, tag: &str| -> String {
        let driver_dir = work.0.join(format!("driver_{tag}"));
        fs::create_dir_all(&driver_dir).expect("create driver dir");
        let driver_file = driver_dir.join("p/Driver.java");
        fs::create_dir_all(driver_file.parent().expect("parent")).expect("create driver pkg");
        fs::write(&driver_file, driver_src).expect("write driver");
        let compile = Command::new("javac")
            .args(["--release", "8", "-cp"])
            .arg(classes_dir)
            .arg("-d")
            .arg(&driver_dir)
            .arg(&driver_file)
            .output()
            .expect("compile driver");
        assert!(
            compile.status.success(),
            "driver compile failed ({tag}): {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let cp = format!("{}:{}", classes_dir.display(), driver_dir.display());
        let run = Command::new("java")
            .args(["-Xverify:all", "-cp", &cp, "p.Driver"])
            .output()
            .expect("run driver");
        assert!(
            run.status.success(),
            "driver run failed ({tag}): {}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8(run.stdout).expect("utf8 stdout")
    };
    let orig_stdout = run_driver(&orig_dir, "orig");
    let recomp_stdout = run_driver(&recompiled_dir, "recomp");
    assert_eq!(orig_stdout, recomp_stdout);
    assert!(
        orig_stdout.contains("ADD:0:22:true;") && orig_stdout.contains("MIN:6:5:true;"),
        "unexpected driver output: {orig_stdout}"
    );
}

#[test]
fn top_level_enum_with_refused_constant_body_leaves_subclasses_unfolded() {
    let work = TempDir::new("top-level-enum-refused");
    let orig_dir = work.0.join("orig");
    fs::create_dir_all(&orig_dir).expect("create orig dir");

    // Constant B declares an extra instance field, which causes the enum constant-body proof to
    // refuse the whole group conservatively. Neither subclass may be marked `FoldedIntoOwner`.
    let enum_src = r#"package p;
public enum RefusedOps {
    A { @Override public int eval(int x) { return x + 1; } },
    B {
        private int bonus = 10;
        @Override public int eval(int x) { return x + bonus; }
    };
    public abstract int eval(int x);
}
"#;
    let _ = compile_java8(&orig_dir, "p/RefusedOps.java", enum_src);

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in fs::read_dir(orig_dir.join("p")).expect("read orig classes") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = format!(
                "p/{}",
                path.file_name().expect("file name").to_string_lossy()
            );
            entries.push((name, fs::read(&path).expect("read class")));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(entries.len(), 3, "expected RefusedOps + 2 subclasses");
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = store_zip(&refs);

    let engine = Engine::new();
    let mut budget = bulk_budget(&[]).expect("bulk budget");
    let snap = engine
        .open(ArtifactInput::bytes(jar), &mut budget)
        .expect("open jar");
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: default_env(&snap, EnvironmentPolicy::PlainJar),
        copy_resources: false,
        path_policy: SourceTreePathPolicy::RefuseCollision,
        workers: 1,
        class_limits: Some(task_limits(&[]).expect("task limits")),
        style: EmissionStyle::Canonical,
    };
    let out_dir = work.0.join("exported");
    let manifest = engine
        .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
        .expect("export_source_tree");

    let owner_unit = manifest
        .units
        .iter()
        .find(|u| u.declared_class.raw().0 == b"p/RefusedOps")
        .expect("RefusedOps unit");
    assert!(
        owner_unit.folded_definitions.is_empty(),
        "refused enum must not report folded_definitions: {:?}",
        owner_unit.folded_definitions
    );
    for idx in 1..=2 {
        let expected_name = format!("p/RefusedOps${idx}");
        let sub_unit = manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == expected_name.as_bytes())
            .unwrap_or_else(|| panic!("missing unit for {expected_name}"));
        assert!(
            !matches!(sub_unit.outcome, SourceUnitOutcome::FoldedIntoOwner { .. }),
            "refused enum subclass {expected_name} must NOT be FoldedIntoOwner, got {:?}",
            sub_unit.outcome
        );
    }
}
