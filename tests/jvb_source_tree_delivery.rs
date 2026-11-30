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
