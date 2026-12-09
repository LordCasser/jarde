//! End-to-end library tests for Change C2:
//! 1. Declarative `ROOT_CONTAINER`, `BOOT_LOADER_ID`, `LoadRoot::{jar_root, jmod_classes}`, and
//!    `EnvironmentRequest::with_boot_domain` over synthetic boot JARs and real-format JMODs
//!    (4-byte `JM\x01\x00` preamble + ZIP with `classes/` prefix), verifying `validate_environment`
//!    produces zero problems, `ParentFirst` delegation reads boot headers and prioritizes `"boot"`
//!    over same-named app classes, and recovery proves subtype relationships from the boot domain.
//! 2. Explicit input validation rejections for `with_boot_domain` (empty roots, `"boot"` loader
//!    collision, `ExplicitDomains`, and `Layout`).
//! 3. Unified closed same-package scope guard across all 3 `Ergonomic` entry points
//!    (`Engine::class_source_with_style`, `Engine::export_source_tree`, and `FocusSession`),
//!    verifying conservative `None` behavior outside single-ZIP `SnapshotAll` + `PlainJar`
//!    (including `with_boot_domain`, `ExplicitClasspath`, `SingleClass`, `ArtifactTree`, and
//!    multi-snapshot), while preserving normal import shortening under closed `PlainJar`.
//! 4. Malformed multi-release entries `META-INF/versions/17/.class` and
//!    `WEB-INF/classes/META-INF/versions/17/.class` are not treated as logical class names.

mod common;

use common::{ScratchDir, class_source_request, compile_java8, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::slice;

/// Constructs a real non-ZIP64 `.jmod` byte image: 4-byte `JM\x01\x00` preamble followed by a
/// stored ZIP archive whose class entries live under `classes/`.
fn store_jmod(class_entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let owned: Vec<(Vec<u8>, &[u8])> = class_entries
        .iter()
        .map(|(name, data)| {
            let mut prefixed = b"classes/".to_vec();
            prefixed.extend_from_slice(name);
            (prefixed, *data)
        })
        .collect();
    let refs: Vec<(&[u8], &[u8])> = owned
        .iter()
        .map(|(name, data)| (name.as_slice(), *data))
        .collect();
    let mut out = b"JM\x01\x00".to_vec();
    out.extend_from_slice(&store_jar(&refs));
    out
}

fn default_budget() -> Budget {
    task_budget(&[]).expect("default task budget")
}

fn base_env(snapshot: &ArtifactSnapshot, policy: EnvironmentPolicy) -> EnvironmentRequest {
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

#[test]
fn load_root_helpers_and_with_boot_domain_resolve_parent_first_for_jar_and_jmod() {
    let scratch = ScratchDir::new("c2-boot-domain");
    let boot_dir = scratch.path().join("boot");
    let app_conflict_dir = scratch.path().join("app_conflict");
    let caller_dir = scratch.path().join("caller");
    fs::create_dir_all(&boot_dir).unwrap();
    fs::create_dir_all(&app_conflict_dir).unwrap();
    fs::create_dir_all(&caller_dir).unwrap();

    // Boot hierarchy: `bootdemo/Boxed extends bootdemo/Base`.
    let base_src = r#"package bootdemo;
public class Base {
    public int tag() { return 1; }
}
"#;
    let boot_boxed_src = r#"package bootdemo;
public class Boxed extends Base {
    public static int bootOnly() { return 42; }
}
"#;
    // Conflicting app class with the SAME internal name `bootdemo/Boxed` that does NOT extend `Base`.
    let app_boxed_src = r#"package bootdemo;
public class Boxed {
    public static int appOnly() { return 99; }
}
"#;
    let caller_src = r#"package app;
import bootdemo.Base;
import bootdemo.Boxed;
public class Caller {
    public static Base widen(Boxed value) {
        return value;
    }
}
"#;
    compile_java8(
        &boot_dir,
        &[
            ("bootdemo/Base.java", base_src),
            ("bootdemo/Boxed.java", boot_boxed_src),
        ],
        false,
    );
    compile_java8(
        &app_conflict_dir,
        &[("bootdemo/Boxed.java", app_boxed_src)],
        false,
    );
    // Compile Caller against the boot hierarchy so bytecode widens Boxed -> Base.
    let caller_java = caller_dir.join("app/Caller.java");
    fs::create_dir_all(caller_java.parent().unwrap()).unwrap();
    fs::write(&caller_java, caller_src).unwrap();
    let cc = std::process::Command::new(common::java_tool("javac"))
        .args(["--release", "8", "-g:none", "-cp"])
        .arg(&boot_dir)
        .arg("-d")
        .arg(&caller_dir)
        .arg(&caller_java)
        .output()
        .expect("javac Caller");
    assert!(
        cc.status.success(),
        "javac Caller failed:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );

    let base_bytes = fs::read(boot_dir.join("bootdemo/Base.class")).unwrap();
    let boot_boxed_bytes = fs::read(boot_dir.join("bootdemo/Boxed.class")).unwrap();
    let app_boxed_bytes = fs::read(app_conflict_dir.join("bootdemo/Boxed.class")).unwrap();
    let caller_bytes = fs::read(caller_dir.join("app/Caller.class")).unwrap();

    // App JAR holds Caller + the conflicting non-subclass bootdemo/Boxed.
    let app_snap = open_snapshot(store_jar(&[
        (b"app/Caller.class", &caller_bytes),
        (b"bootdemo/Boxed.class", &app_boxed_bytes),
    ]));
    let standalone_caller_snap = open_snapshot(caller_bytes.clone());

    let boot_jar_snap = open_snapshot(store_jar(&[
        (b"bootdemo/Base.class", &base_bytes),
        (b"bootdemo/Boxed.class", &boot_boxed_bytes),
    ]));
    let boot_jmod_snap = open_snapshot(store_jmod(&[
        (b"bootdemo/Base.class", &base_bytes),
        (b"bootdemo/Boxed.class", &boot_boxed_bytes),
    ]));
    assert_eq!(boot_jar_snap.kind(), ArtifactKind::Zip);
    assert_eq!(boot_jmod_snap.kind(), ArtifactKind::Zip);

    // Check public constants and LoadRoot constructors.
    assert_eq!(ROOT_CONTAINER, "root");
    assert_eq!(BOOT_LOADER_ID, "boot");
    assert_eq!(
        LoadRoot::jar_root(boot_jar_snap.id().clone()),
        LoadRoot::Container {
            origin: ContainerOrigin {
                snapshot: boot_jar_snap.id().clone(),
                root_container: ContainerId("root".to_owned()),
                steps: Vec::new(),
            },
            prefix: ArchiveNameBytes(Vec::new()),
        }
    );
    assert_eq!(
        LoadRoot::jmod_classes(boot_jmod_snap.id().clone()),
        LoadRoot::Container {
            origin: ContainerOrigin {
                snapshot: boot_jmod_snap.id().clone(),
                root_container: ContainerId("root".to_owned()),
                steps: Vec::new(),
            },
            prefix: ArchiveNameBytes(b"classes/".to_vec()),
        }
    );

    let engine = Engine::new();

    // Control without boot domain: app's conflicting Boxed does NOT extend Base, so Caller.widen
    // cannot recover as clean `return arg0;` without boot precedence.
    let app_only_env = base_env(&app_snap, EnvironmentPolicy::PlainJar);
    let app_only_res = app_only_env
        .build(slice::from_ref(&app_snap))
        .expect("build app-only env");
    let app_only_resolve = engine
        .resolve_symbol(
            slice::from_ref(&app_snap),
            &ResolutionRequest {
                environment: app_only_res,
                target: SymbolRef::Class {
                    owner: JvmBytes::from_unicode("bootdemo/Boxed"),
                },
                use_kind: ReferenceUse::ClassReference,
                caller: CallerContext {
                    loader: LoaderId("app".to_owned()),
                    enclosing: None,
                },
                dispatch: None,
            },
            &mut default_budget(),
        )
        .expect("resolve app-only Boxed");
    assert_eq!(app_only_resolve.state, Some(ResolutionState::Resolved));
    assert_eq!(
        app_only_resolve.resolved.as_ref().unwrap().loader,
        LoaderId("app".to_owned())
    );
    assert_eq!(
        app_only_resolve
            .resolved
            .as_ref()
            .unwrap()
            .definition
            .snapshot(),
        app_snap.id()
    );

    // Exercise both boot JAR and real-format boot JMOD (`JM\x01\x00` + `classes/`).
    for (label, boot_snap, boot_root) in [
        (
            "boot-jar",
            &boot_jar_snap,
            LoadRoot::jar_root(boot_jar_snap.id().clone()),
        ),
        (
            "boot-jmod",
            &boot_jmod_snap,
            LoadRoot::jmod_classes(boot_jmod_snap.id().clone()),
        ),
    ] {
        let content = vec![app_snap.clone(), boot_snap.clone()];
        let env_req = base_env(&app_snap, EnvironmentPolicy::PlainJar)
            .with_boot_domain(vec![boot_root.clone()])
            .expect("with_boot_domain succeeds");

        // Exact LoadDomain shape verification.
        let res_env = env_req.build(&content).expect("build boot env");
        let (problems, _identity) = validate_environment(&content, &res_env);
        assert!(
            problems.is_empty(),
            "{label}: expected 0 environment problems, got {problems:?}"
        );
        assert_eq!(res_env.domains.len(), 2);
        assert_eq!(res_env.domains[0].loader, LoaderId("boot".to_owned()));
        assert_eq!(res_env.domains[0].parent_loader, None);
        assert_eq!(res_env.domains[0].delegation, DelegationPolicy::ParentFirst);
        assert_eq!(res_env.domains[0].module_mode, ModuleMode::ClassPath);
        assert_eq!(
            res_env.domains[0].external_override,
            RuntimeUncertainty::None
        );
        assert_eq!(
            res_env.domains[0].runtime_transformation,
            RuntimeUncertainty::None
        );
        assert_eq!(res_env.domains[1].loader, LoaderId("app".to_owned()));
        assert_eq!(
            res_env.domains[1].parent_loader,
            Some(LoaderId("boot".to_owned()))
        );
        assert_eq!(res_env.domains[1].delegation, DelegationPolicy::ParentFirst);
        assert_eq!(res_env.domains[1].module_mode, ModuleMode::ClassPath);
        assert_eq!(
            res_env.domains[1].external_override,
            RuntimeUncertainty::None
        );
        assert_eq!(
            res_env.domains[1].runtime_transformation,
            RuntimeUncertainty::None
        );

        // ParentFirst precedence: same-named `bootdemo/Boxed` resolves from `boot`, NOT `app`!
        let boxed_report = engine
            .resolve_symbol(
                &content,
                &ResolutionRequest {
                    environment: res_env.clone(),
                    target: SymbolRef::Class {
                        owner: JvmBytes::from_unicode("bootdemo/Boxed"),
                    },
                    use_kind: ReferenceUse::ClassReference,
                    caller: CallerContext {
                        loader: LoaderId("app".to_owned()),
                        enclosing: None,
                    },
                    dispatch: None,
                },
                &mut default_budget(),
            )
            .expect("resolve Boxed with boot domain");
        assert!(boxed_report.environment_problems.is_empty());
        assert_eq!(boxed_report.state, Some(ResolutionState::Resolved));
        let resolved_boxed = boxed_report.resolved.expect("resolved bootdemo/Boxed");
        assert_eq!(
            resolved_boxed.loader,
            LoaderId("boot".to_owned()),
            "{label}: ParentFirst must delegate bootdemo/Boxed to boot domain"
        );
        assert_eq!(
            resolved_boxed.definition.snapshot(),
            boot_snap.id(),
            "{label}: resolved bootdemo/Boxed must come from boot snapshot"
        );

        // Boot-only class `bootdemo/Base` resolves from `boot`.
        let base_report = engine
            .resolve_symbol(
                &content,
                &ResolutionRequest {
                    environment: res_env,
                    target: SymbolRef::Class {
                        owner: JvmBytes::from_unicode("bootdemo/Base"),
                    },
                    use_kind: ReferenceUse::ClassReference,
                    caller: CallerContext {
                        loader: LoaderId("app".to_owned()),
                        enclosing: None,
                    },
                    dispatch: None,
                },
                &mut default_budget(),
            )
            .expect("resolve Base with boot domain");
        assert_eq!(base_report.state, Some(ResolutionState::Resolved));
        assert_eq!(
            base_report.resolved.as_ref().unwrap().loader,
            LoaderId("boot".to_owned())
        );
        assert_eq!(
            base_report.resolved.as_ref().unwrap().definition.snapshot(),
            boot_snap.id()
        );

        // Full method recovery proves `bootdemo/Boxed <: bootdemo/Base` from the boot domain!
        let op_req = MethodOperationRequest {
            method: MethodRef::Name {
                class: ClassNameQuery::internal("app/Caller"),
                name: JvmBytes::from_unicode("widen"),
                descriptor: Some(JvmBytes::from_unicode("(Lbootdemo/Boxed;)Lbootdemo/Base;")),
            },
            environment: env_req,
        };
        let OperationOutcome::Performed(rec) = engine
            .recover_target_with_evidence(
                &content,
                SourceTarget::JAVA_8,
                &op_req,
                &RecoveryEvidenceRequest::essential(),
                &mut default_budget(),
            )
            .expect("recover_target with boot domain")
        else {
            panic!("{label}: expected Performed recovery");
        };
        assert_eq!(rec.recovered.recovery().quality, Quality::Structured);
        assert!(
            rec.recovered.recovery().text.contains("return arg0;"),
            "{label}: expected structured return arg0;\n{}",
            rec.recovered.recovery().text
        );
        assert!(
            !rec.recovered.recovery().text.contains("@bytecode"),
            "{label}: unexpected @bytecode fallback:\n{}",
            rec.recovered.recovery().text
        );
    }

    // Also verify `SingleClass` and empty `ExplicitClasspath` base policies with `with_boot_domain`.
    let single_env_req = base_env(&standalone_caller_snap, EnvironmentPolicy::SingleClass)
        .with_boot_domain(vec![LoadRoot::jmod_classes(boot_jmod_snap.id().clone())])
        .expect("SingleClass with_boot_domain");
    let single_content = vec![standalone_caller_snap.clone(), boot_jmod_snap.clone()];
    let single_res_env = single_env_req
        .build(&single_content)
        .expect("build SingleClass boot env");
    assert!(
        validate_environment(&single_content, &single_res_env)
            .0
            .is_empty()
    );
    assert_eq!(
        single_res_env.domains[1].roots,
        vec![LoadRoot::StandaloneClass {
            snapshot: standalone_caller_snap.id().clone(),
        }]
    );

    let empty_cp_req = base_env(
        &app_snap,
        EnvironmentPolicy::ExplicitClasspath { roots: Vec::new() },
    )
    .with_boot_domain(vec![LoadRoot::jar_root(boot_jar_snap.id().clone())])
    .expect("empty ExplicitClasspath with_boot_domain preserves empty app roots");
    let empty_cp_content = vec![app_snap.clone(), boot_jar_snap.clone()];
    let empty_cp_res_env = empty_cp_req
        .build(&empty_cp_content)
        .expect("build empty ExplicitClasspath boot env");
    assert!(
        validate_environment(&empty_cp_content, &empty_cp_res_env)
            .0
            .is_empty()
    );
    assert!(empty_cp_res_env.domains[1].roots.is_empty());
}

#[test]
fn with_boot_domain_rejects_empty_roots_loader_collision_and_unsupported_policies() {
    let app_snap = open_snapshot(store_jar(&[]));
    let boot_snap = open_snapshot(store_jar(&[]));
    let boot_root = LoadRoot::jar_root(boot_snap.id().clone());

    // 1. Empty boot roots.
    let err = base_env(&app_snap, EnvironmentPolicy::PlainJar)
        .with_boot_domain(Vec::new())
        .expect_err("empty boot roots must fail");
    assert!(
        matches!(err, Error::InvalidInput { ref code, .. } if code == "boot_domain_empty_roots"),
        "unexpected error: {err:?}"
    );

    // 2. Loader collision with reserved `"boot"`.
    let mut colliding = base_env(&app_snap, EnvironmentPolicy::PlainJar);
    colliding.loader = LoaderId(BOOT_LOADER_ID.to_owned());
    let err = colliding
        .with_boot_domain(vec![boot_root.clone()])
        .expect_err("boot loader collision must fail");
    assert!(
        matches!(err, Error::InvalidInput { ref code, .. } if code == "boot_domain_loader_collision"),
        "unexpected error: {err:?}"
    );

    // 3. Unsupported base policy: already ExplicitDomains.
    let wrapped = base_env(&app_snap, EnvironmentPolicy::PlainJar)
        .with_boot_domain(vec![boot_root.clone()])
        .expect("first wrap succeeds");
    let err = wrapped
        .with_boot_domain(vec![boot_root.clone()])
        .expect_err("double wrap ExplicitDomains must fail");
    assert!(
        matches!(err, Error::InvalidInput { ref code, .. } if code == "boot_domain_policy_unsupported"),
        "unexpected error: {err:?}"
    );

    // 4. Unsupported base policy: Layout.
    let err = base_env(
        &app_snap,
        EnvironmentPolicy::Layout {
            mode: LayoutMode::War,
        },
    )
    .with_boot_domain(vec![boot_root])
    .expect_err("Layout policy must fail");
    assert!(
        matches!(err, Error::InvalidInput { ref code, .. } if code == "boot_domain_policy_unsupported"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn ergonomic_closed_same_package_guard_holds_across_class_source_source_tree_and_focus() {
    let scratch = ScratchDir::new("c2-ergo-guards");
    let orig_dir = scratch.path().join("orig");
    let other_dir = scratch.path().join("other");
    fs::create_dir_all(&orig_dir).unwrap();
    fs::create_dir_all(&other_dir).unwrap();

    let use_stream_src = r#"package guardpkg;

import java.io.PrintStream;

public class UseStream {
    public static void log(java.lang.Object arg) {
        PrintStream out = java.lang.System.out;
        if (arg == null) {
            out.println("val=" + 3.14);
        }
    }
}
"#;
    // A colliding class in another archive under the SAME package `guardpkg`: proves why
    // non-PlainJar / multi-snapshot environments must NOT shorten `java.io.PrintStream`!
    let colliding_ps_src = r#"package guardpkg;
public class PrintStream {}
"#;
    compile_java8(
        &orig_dir,
        &[("guardpkg/UseStream.java", use_stream_src)],
        false,
    );
    compile_java8(
        &other_dir,
        &[("guardpkg/PrintStream.java", colliding_ps_src)],
        false,
    );

    let use_stream_bytes = fs::read(orig_dir.join("guardpkg/UseStream.class")).unwrap();
    let colliding_ps_bytes = fs::read(other_dir.join("guardpkg/PrintStream.class")).unwrap();

    let app_jar = open_snapshot(store_jar(&[(
        b"guardpkg/UseStream.class",
        &use_stream_bytes,
    )]));
    let boot_jar = open_snapshot(store_jar(&[(
        b"guardpkg/PrintStream.class",
        &colliding_ps_bytes,
    )]));
    let standalone_snap = open_snapshot(use_stream_bytes.clone());

    let assert_shortened = |label: &str, text: &str| {
        assert!(
            text.contains("import java.io.PrintStream;"),
            "{label} closed PlainJar should insert PrintStream import:\n{text}"
        );
        assert!(
            text.contains("3.14"),
            "{label} should apply ergonomic decimal float:\n{text}"
        );
        assert!(
            !text.contains("extends java.lang.Object"),
            "{label} should omit extends Object:\n{text}"
        );
    };
    let assert_conservative = |label: &str, text: &str| {
        assert!(
            !text.contains("import "),
            "{label} non-closed scope MUST NOT insert imports:\n{text}"
        );
        assert!(
            text.contains("java.io.PrintStream"),
            "{label} non-closed scope MUST retain java.io.PrintStream FQCN:\n{text}"
        );
        assert!(
            text.contains("3.14"),
            "{label} should still apply scope-independent decimal float:\n{text}"
        );
        assert!(
            !text.contains("extends java.lang.Object"),
            "{label} should still apply scope-independent extends Object elision:\n{text}"
        );
    };

    let engine = Engine::new();

    // Environments to test across all 3 entry points:
    let plain_env = base_env(&app_jar, EnvironmentPolicy::PlainJar);
    let boot_env = base_env(&app_jar, EnvironmentPolicy::PlainJar)
        .with_boot_domain(vec![LoadRoot::jar_root(boot_jar.id().clone())])
        .unwrap();
    let explicit_cp_env = base_env(
        &app_jar,
        EnvironmentPolicy::ExplicitClasspath {
            roots: vec![LoadRoot::jar_root(app_jar.id().clone())],
        },
    );
    let single_class_env = base_env(&standalone_snap, EnvironmentPolicy::SingleClass);
    let mut tree_env = plain_env.clone();
    tree_env.scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId(ROOT_CONTAINER.to_owned()),
    };

    let cases: Vec<(&str, Vec<ArtifactSnapshot>, EnvironmentRequest, bool)> = vec![
        (
            "PlainJar-single",
            vec![app_jar.clone()],
            plain_env.clone(),
            true,
        ),
        (
            "ExplicitDomains-with-boot",
            vec![app_jar.clone(), boot_jar.clone()],
            boot_env,
            false,
        ),
        (
            "ExplicitClasspath-single",
            vec![app_jar.clone()],
            explicit_cp_env,
            false,
        ),
        (
            "SingleClass-standalone",
            vec![standalone_snap.clone()],
            single_class_env,
            false,
        ),
        (
            "ArtifactTree-single",
            vec![app_jar.clone()],
            tree_env,
            false,
        ),
        (
            "PlainJar-multi-snapshot",
            vec![app_jar.clone(), boot_jar.clone()],
            plain_env.clone(),
            false,
        ),
    ];

    for (idx, (label, content, env, expect_shortened)) in cases.iter().enumerate() {
        // (1) Engine::class_source_with_style(Ergonomic)
        let cs_req = ClassSourceRequest {
            source_target: SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal("guardpkg/UseStream"),
            },
            environment: env.clone(),
        };
        let OperationOutcome::Performed(cs_report) = engine
            .class_source_with_style(
                content,
                &cs_req,
                EmissionStyle::Ergonomic,
                &RecoveryEvidenceRequest::essential(),
                &mut default_budget(),
            )
            .unwrap_or_else(|e| panic!("class_source({label}) failed: {e:?}"))
        else {
            panic!("class_source({label}) expected Performed");
        };
        if *expect_shortened {
            assert_shortened(&format!("class_source/{label}"), &cs_report.text);
        } else {
            assert_conservative(&format!("class_source/{label}"), &cs_report.text);
        }

        // (2) Engine::export_source_tree(Ergonomic)
        let tree_out = scratch.path().join(format!("tree_{idx}"));
        let st_req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_8,
            environment: env.clone(),
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: Some(task_limits(&[]).unwrap()),
            style: EmissionStyle::Ergonomic,
        };
        let manifest = engine
            .export_source_tree(content, &st_req, &tree_out, &mut bulk_budget(&[]).unwrap())
            .unwrap_or_else(|e| panic!("source_tree({label}) failed: {e:?}"));
        assert!(
            matches!(manifest.execution, ExecutionReport::Complete { .. }),
            "source_tree({label}) not complete: {:?}",
            manifest.execution
        );
        let written_text = fs::read_to_string(tree_out.join("sources/guardpkg/UseStream.java"))
            .unwrap_or_else(|e| panic!("read source_tree({label}): {e}"));
        if *expect_shortened {
            assert_shortened(&format!("source_tree/{label}"), &written_text);
        } else {
            assert_conservative(&format!("source_tree/{label}"), &written_text);
        }

        // (3) FocusSession(Ergonomic, CoreClasses)
        let mut focus_session = FocusSession::new(env.clone(), FocusSessionConfig::default());
        let focus_window = FocusWindow {
            seed: FocusSeed::ClassName {
                internal_name: JvmBytes::from_unicode("guardpkg/UseStream"),
            },
            strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
            recovery: FocusRecoveryMode::CoreClasses,
            source_target: SourceTarget::JAVA_8,
            style: EmissionStyle::Ergonomic,
            budget: FocusWindowBudget::default(),
        };
        let focus_report = focus_session
            .focus(
                &engine,
                content,
                &focus_window,
                &mut bulk_budget(&[]).unwrap(),
            )
            .unwrap_or_else(|e| panic!("focus({label}) failed: {e:?}"));
        assert!(
            matches!(focus_report.execution, ExecutionReport::Complete { .. }),
            "focus({label}) not complete: {:?}",
            focus_report.execution
        );
        assert_eq!(focus_report.class_slices.len(), 1);
        let focus_text = &focus_report.class_slices[0].text;
        if *expect_shortened {
            assert_shortened(&format!("focus/{label}"), focus_text);
        } else {
            assert_conservative(&format!("focus/{label}"), focus_text);
        }
    }

    // Reusing one PlainJar FocusSession across multi-snapshot then single-snapshot must NOT leak
    // conservative or shortened cached ergonomic output across calls!
    let mut reused_session = FocusSession::new(plain_env, FocusSessionConfig::default());
    let win = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("guardpkg/UseStream"),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_8,
        style: EmissionStyle::Ergonomic,
        budget: FocusWindowBudget::default(),
    };
    let rep_multi = reused_session
        .focus(
            &engine,
            &[app_jar.clone(), boot_jar],
            &win,
            &mut bulk_budget(&[]).unwrap(),
        )
        .expect("reused multi-snapshot focus");
    assert_conservative("focus-reused/multi", &rep_multi.class_slices[0].text);
    let rep_single = reused_session
        .focus(
            &engine,
            slice::from_ref(&app_jar),
            &win,
            &mut bulk_budget(&[]).unwrap(),
        )
        .expect("reused single-snapshot focus");
    assert_shortened("focus-reused/single", &rep_single.class_slices[0].text);
}

#[test]
fn meta_inf_versions_empty_class_entries_are_excluded_from_candidate_path_filtering() {
    let scratch = ScratchDir::new("c2-mr-empty-class");
    let orig_dir = scratch.path().join("orig");
    fs::create_dir_all(&orig_dir).unwrap();
    compile_java8(
        &orig_dir,
        &[("pkg/Valid.java", "package pkg; public class Valid {}")],
        false,
    );
    let valid_bytes = fs::read(orig_dir.join("pkg/Valid.class")).unwrap();

    // Include malformed empty-name multi-release `.class` entries alongside a normal class.
    let jar = open_snapshot(store_jar(&[
        (b"pkg/Valid.class", &valid_bytes),
        (b"META-INF/versions/17/.class", &valid_bytes),
        (b"WEB-INF/classes/META-INF/versions/17/.class", &valid_bytes),
    ]));

    let engine = Engine::new();
    // Before fixing `strip_meta_inf_versions_prefix`, `META-INF/versions/17/.class` fell back to
    // logical name `META-INF/versions/17/` and falsely matched prefix `META-INF`.
    let filtered = engine
        .list_class_candidates_filtered(
            &jar,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter {
                prefix: Some("META-INF".to_owned()),
                package: None,
                contains: None,
                match_basis: ClassFilterBasis::CandidatePath,
            },
            &ClassListingPage::default(),
            &mut default_budget(),
        )
        .expect("filtered listing");
    assert!(
        filtered.items.is_empty(),
        "empty-name META-INF/versions/17/.class entries must not match logical prefix META-INF: {:?}",
        filtered.items
    );

    // Normal class in `pkg/` still matches as expected.
    let valid_filtered = engine
        .list_class_candidates_filtered(
            &jar,
            &PhysicalScope::SnapshotAll,
            &ClassListingFilter {
                prefix: Some("pkg/".to_owned()),
                package: None,
                contains: None,
                match_basis: ClassFilterBasis::CandidatePath,
            },
            &ClassListingPage::default(),
            &mut default_budget(),
        )
        .expect("pkg filtered listing");
    assert_eq!(valid_filtered.items.len(), 1);

    // Confirm class_source still works cleanly under PlainJar + Ergonomic despite malformed entries.
    let req = class_source_request(&jar, "pkg/Valid", EnvironmentPolicy::PlainJar);
    let OperationOutcome::Performed(cs) = engine
        .class_source_with_style(
            slice::from_ref(&jar),
            &req,
            EmissionStyle::Ergonomic,
            &RecoveryEvidenceRequest::essential(),
            &mut default_budget(),
        )
        .expect("class_source Valid")
    else {
        panic!("expected Performed");
    };
    assert!(matches!(cs.execution, ExecutionReport::Complete { .. }));
}
