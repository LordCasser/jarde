//! The A4.1 stage-proof sweep: [`super::summary::reconcile_method_summaries`] runs for **every**
//! method a corpus drives to a completed region tree, not only the shapes the dedicated pins
//! construct. The fixture families below cover the structural axes the walk composes — loops and
//! their breaks/continues, do-while bodies, named catch and finally combinations, switch and
//! string switch, guards, TWR, lambda and enum lowering — and the `#[ignore]` sweep adds the
//! fixed real package (the bcprov jar, read-only) behind the same proof.
//!
//! A reconciliation failure is a substrate-or-tree bug this suite catches; it is never a refusal
//! the recovery itself produces, so a method that cannot be driven is accounted as skipped, never
//! silently dropped, and only a non-empty mismatch list fails.

use std::fs;
use std::path::{Path, PathBuf};

use super::Recovered;
use super::finite_loop_catch_tests::{ample_budget, try_with_frozen_method_ir};
use super::summary::{RegionSummaryMismatch, reconcile_method_summaries};
use jarde_jvm::method_ir::{CanonicalCfg, SsaTable};
use jarde_reader::budget::Budget;
use jarde_reader::classfile::{InspectionMode, inspect_header};

use crate::decode::Operations;

/// The bcprov jar the real-package sweep reads, as `s38` records it; the location is
/// machine-specific, so it can be overridden with `JARDE_S4_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

/// The fixture families the always-on sweep reads, one structural axis each.
const SWEEP_FAMILIES: &[&str] = &[
    "recover-proved-loop-break-branch-bodies",
    "recover-proved-post-test-loop-return-leaves",
    "recover-proved-loop-continue-ladder-joins",
    "recover-proved-prefixed-catch-retry-loops",
    "recover-branching-named-catch-retry-loops",
    "recover-nested-lock-finally-bodies",
    "recover-io-resource-finally",
    "p3-multi-resource-twr",
    "p3-string-switch-variants",
    "p3-switch-loop-exits",
    "p3-conditional-finally",
    "p3-typed-catch",
    "p3-lambda-adaptation",
    "enum-string-field-name",
    "recovered-inputs",
    "p3-loop-catch-retry",
    "cf08-entry-split",
    "java8/cf11-for-condition",
    "p3-loop-gateway",
    "shared-latch-nested-loops",
];

/// The budget the jar-level sweep operations (open, enumerate, read) run under: the corpus is
/// larger than one test fixture, so the archive and input limits are lifted while the per-method
/// drive keeps the frozen [`ample_budget`] it has always run on. The archive-entry limit covers
/// the per-read central-directory rescans (`read_entry` walks the directory from its start to
/// locate an ordinal), whose sum over a whole jar is quadratic in its entry count.
fn corpus_budget() -> Budget {
    Budget::new(jarde_reader::budget::Limits {
        input_bytes: 1 << 26,
        archive_entries: 1 << 22,
        entry_bytes: 1 << 26,
        read_bytes: 1 << 26,
        class_bytes: 1 << 20,
        attribute_bytes: 1 << 20,
        code_bytes: 1 << 20,
        result_items: 1 << 20,
        output_bytes: 1 << 26,
        class_headers: 1 << 12,
        method_bodies: 1 << 12,
        ir_items: 1 << 20,
        ir_edges: 1 << 20,
        analysis_steps: 1 << 24,
        normalization_clones: 1 << 20,
        nested_depth: 32,
        dependency_depth: 32,
        elapsed_millis: u64::MAX,
    })
}

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

/// Every `*.class` file under `dir`, in sorted order, so the sweep reads the same classes in the
/// same order on every run.
fn collect_class_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_file() {
            if path
                .extension()
                .is_some_and(|extension| extension == "class")
            {
                out.push(path);
            }
        } else if path.is_dir() {
            collect_class_files(&path, out);
        }
    }
}

/// What one sweep drove, skipped and failed.
#[derive(Default)]
struct SweepAccount {
    classes: u64,
    recovered: u64,
    skipped: Vec<(String, String)>,
    failures: Vec<String>,
}

impl SweepAccount {
    fn line(&self) -> String {
        format!(
            "classes {} / recovered {} / skipped {} / failures {}",
            self.classes,
            self.recovered,
            self.skipped.len(),
            self.failures.len()
        )
    }
}

/// The reconciliation check the sweep drives every method with: an empty mismatch list is the
/// method's A4.1 proof, and every mismatch is recorded — a mismatch is a failure of the claim,
/// not a method the drive could not reach, so it must not dissolve into the skip account.
fn reconcile_check(
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    recovered: &Recovered,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    let mut budget = ample_budget();
    match reconcile_method_summaries(recovered, canonical, ssa, operations, &mut budget) {
        Ok(mismatches) if !mismatches.is_empty() => {
            failures.push(render_mismatches(&mismatches));
        }
        Ok(_) => {}
        Err(stop) => return Err(format!("the reconciliation stops: {stop:?}")),
    }
    Ok(())
}

fn render_mismatches(mismatches: &[RegionSummaryMismatch]) -> String {
    let mut rendered = String::new();
    for mismatch in mismatches {
        rendered.push_str(&format!("\n  {mismatch:?}"));
    }
    rendered
}

/// Sweep one class: every method with a `Code` attribute drives the frozen path and reconciles.
///
/// The header here only enumerates the methods to drive, so it reads in [`InspectionMode::Forensic`]:
/// evidence fixtures record later dialects than the strict registry validates, and strictness at
/// this enumeration step would silently exclude exactly the historical inputs from the account.
/// The drive's own read keeps its own policy.
fn sweep_class(class_path: Option<&str>, class_bytes: &[u8], account: &mut SweepAccount) {
    account.classes += 1;
    let mut budget = corpus_budget();
    let inspection = match inspect_header(class_bytes, &mut budget, InspectionMode::Forensic) {
        Ok(inspection) => inspection,
        Err(error) => {
            account.skipped.push((
                origin_label(class_path),
                format!("the header does not inspect: {error:?}"),
            ));
            return;
        }
    };
    let origin = inspection
        .header
        .this_class
        .to_unicode()
        .unwrap_or_else(|_| origin_label(class_path));
    for method in &inspection.header.methods {
        let has_code = method
            .attributes
            .iter()
            .any(|attribute| attribute.name.raw().0 == b"Code");
        if !has_code {
            continue;
        }
        let label = format!(
            "{origin}::{}{}",
            method
                .name
                .to_unicode()
                .unwrap_or_else(|_| "<mutf8>".to_owned()),
            method
                .descriptor
                .to_unicode()
                .unwrap_or_else(|_| "<mutf8>".to_owned())
        );
        let mut method_failures = Vec::new();
        let outcome = try_with_frozen_method_ir(
            class_bytes,
            &method.name.raw().0,
            &method.descriptor.raw().0,
            |canonical, _view, ssa, operations, _code, recovered| {
                reconcile_check(canonical, ssa, operations, recovered, &mut method_failures)
            },
        );
        match outcome {
            Ok(()) => {
                account.recovered += 1;
                for failure in method_failures {
                    account.failures.push(format!("{label}:{failure}"));
                }
            }
            Err(reason) => account.skipped.push((label, reason)),
        }
    }
}

fn origin_label(class_path: Option<&str>) -> String {
    class_path.unwrap_or("<class>").to_owned()
}

/// Sweep every class of every fixture family, then report the account.
fn sweep_families() -> SweepAccount {
    let root = fixture_root();
    let mut account = SweepAccount::default();
    for family in SWEEP_FAMILIES {
        let mut class_files = Vec::new();
        collect_class_files(&root.join(family), &mut class_files);
        assert!(
            !class_files.is_empty(),
            "the fixture family {family} resolves to no class files: the sweep would be vacuous"
        );
        for path in &class_files {
            let bytes = fs::read(path).unwrap_or_else(|error| {
                panic!("the fixture class {} reads: {error}", path.display())
            });
            let relative = path
                .strip_prefix(&root)
                .map(|relative| relative.display().to_string())
                .ok();
            sweep_class(relative.as_deref(), &bytes, &mut account);
        }
    }
    account
}

#[test]
fn the_fixture_corpus_reconciles_with_the_cfg_and_ssa_of_the_same_run() {
    let account = sweep_families();
    eprintln!("A4.1 fixture sweep: {}", account.line());
    for (label, reason) in &account.skipped {
        eprintln!("  skipped {label}: {reason}");
    }
    assert!(
        account.failures.is_empty(),
        "A4.1 mismatches across the fixture corpus:{}",
        account.failures.join("\n")
    );
    assert!(account.recovered > 0, "the sweep drove no method");
}

#[test]
#[ignore = "needs the external read-only bcprov jar (see the module header): `cargo test -p jarde-java --lib summary_corpus -- --ignored`; the location can be overridden with JARDE_S4_BCPROV_JAR"]
fn the_bcprov_package_reconciles_with_the_cfg_and_ssa_of_the_same_run() {
    let jar_path = std::env::var("JARDE_S4_BCPROV_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR));
    let jar_bytes = fs::read(&jar_path).expect("the external bcprov jar is readable");
    let mut budget = corpus_budget();
    let snapshot = jarde_reader::artifact::ArtifactSnapshot::open(
        jarde_reader::artifact::ArtifactInput::bytes(jar_bytes),
        &mut budget,
    )
    .expect("the bcprov jar opens as an artifact");
    let entries = snapshot
        .enumerate(&mut budget)
        .expect("the bcprov jar enumerates");
    let mut account = SweepAccount::default();
    for entry in &entries.entries {
        let read = match snapshot.read_entry(entry, &mut budget) {
            Ok(read) => read,
            Err(error) => {
                account.skipped.push((
                    format!("entry {}", entry.id.ordinal),
                    format!("the entry does not read: {error:?}"),
                ));
                continue;
            }
        };
        sweep_class(None, &read.bytes, &mut account);
    }
    account.skipped.retain(|(label, _)| label != "<class>");
    eprintln!("A4.1 bcprov sweep: {}", account.line());
    for (label, reason) in &account.skipped {
        eprintln!("  skipped {label}: {reason}");
    }
    assert!(
        account.failures.is_empty(),
        "A4.1 mismatches across the bcprov package:{}",
        account.failures.join("\n")
    );
    assert!(account.recovered > 0, "the bcprov sweep drove no method");
}

/// The S4-5.3 gate-level probe for the protected-loop break shape (the diagnosis behind the
/// three ignored family-two morphs): the shape's own walker drives
/// [`super::Walker::loop_break_body_candidate_routes`] and [`super::Walker::prove_for_header`]
/// directly, so each gate's answer is readable without walking the whole try body. The finding
/// this probe pins: the natural set holds the break's fall-through goto block (it is the
/// branch's own body block), so the route's inside/outside split finds no outside arm and
/// returns no candidates -- the attach never happens, and the loop quotes on its own coverage.
/// `cargo test -p jarde-java --lib diagnostic_gate_level -- --ignored --nocapture`.
#[test]
#[ignore]
fn diagnostic_gate_level_protected_loop() {
    use crate::concat::Plan;
    use crate::init::Sites;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("jarde-diag-gates-{nonce}"));
    std::fs::create_dir_all(&dir).unwrap();
    let source = r#"
public class CatchProtectedLoop {
    public static int test(int n) {
        int acc = 0;
        int i = 0;
        try {
            for (; i < n; i++) {
                acc += 10 / (i == 1 ? 0 : 1);
                if (i == 3) {
                    break;
                }
            }
        } catch (ArithmeticException e) {
            acc += 100;
        }
        return acc;
    }
}
"#;
    std::fs::write(dir.join("CatchProtectedLoop.java"), source).unwrap();
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(dir.join("CatchProtectedLoop.java"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = std::fs::read(dir.join("CatchProtectedLoop.class")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    let mut budget = Budget::new({
        let mut limits = <jarde_reader::budget::Limits as Default>::default();
        limits.input_bytes = 1 << 20;
        limits.archive_entries = 100;
        limits.entry_bytes = 1 << 20;
        limits.read_bytes = 1 << 20;
        limits.class_bytes = 1 << 20;
        limits.attribute_bytes = 1 << 20;
        limits.code_bytes = 1 << 20;
        limits.result_items = 1 << 20;
        limits.output_bytes = 1 << 20;
        limits.class_headers = 100;
        limits.method_bodies = 100;
        limits.ir_items = 1 << 20;
        limits.ir_edges = 1 << 20;
        limits.analysis_steps = 1 << 20;
        limits.normalization_clones = 1 << 20;
        limits.nested_depth = 32;
        limits.dependency_depth = 32;
        limits.elapsed_millis = u64::MAX;
        limits
    });
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("the shape opens");
    let owner = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(&bytes).to_hex().to_string()),
            length: u64::try_from(bytes.len()).unwrap(),
        },
        variant: PhysicalVariant::Base,
    };
    let domain = LoadDomain {
        loader: LoaderId("app".to_owned()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let analysis = analyze_method_ir(
        &[snapshot.clone()],
        &MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method: PhysicalMethodId {
                owner,
                name: JvmBytes(b"test".to_vec()),
                descriptor: JvmBytes(b"(I)I".to_vec()),
            },
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("the shape analyzes");
    let ir = analysis.ir();
    let canonical = ir.canonical().expect("canonical");
    let ssa = ir.ssa().expect("ssa");
    let code = ir.code().expect("code");
    let pool = ir.constant_pool();
    let operations = Operations::of(code, pool);
    let view = crate::normal_flow::NormalFlowView::build(canonical, &mut budget).expect("view");
    let chains = Plan::empty();
    let sites = Sites::empty();
    let mut gate_budget = Budget::new({
        let mut limits = <jarde_reader::budget::Limits as Default>::default();
        limits.input_bytes = 1 << 20;
        limits.archive_entries = 100;
        limits.entry_bytes = 1 << 20;
        limits.read_bytes = 1 << 20;
        limits.class_bytes = 1 << 20;
        limits.attribute_bytes = 1 << 20;
        limits.code_bytes = 1 << 20;
        limits.result_items = 1 << 20;
        limits.output_bytes = 1 << 20;
        limits.class_headers = 100;
        limits.method_bodies = 100;
        limits.ir_items = 1 << 20;
        limits.ir_edges = 1 << 20;
        limits.analysis_steps = 1 << 20;
        limits.normalization_clones = 1 << 20;
        limits.nested_depth = 32;
        limits.dependency_depth = 32;
        limits.elapsed_millis = u64::MAX;
        limits
    });
    let mut gate_walker = super::Walker {
        canonical,
        edge_index: super::CanonicalEdgeIndex::from_canonical(canonical),
        view: &view,
        ssa,
        operations: &operations,
        pool,
        chains: &chains,
        sites: &sites,
        code,
        method_synchronized: Some(false),
        has_reachable_explicit_monitor: false,
        return_is_boolean: false,
        handlers: &code.exception_handlers,
        profile: &crate::pass::JAVA_8,
        budget: &mut gate_budget,
        catch_joins: std::collections::BTreeSet::new(),
        loop_catch_terminal_owners: Vec::new(),
        fragmented: None,
        excluded_edge_nodes: std::collections::BTreeSet::new(),
        visited: std::collections::BTreeSet::new(),
        unclosed_tail_at: None,
        own_monitor: None,
        depth: 0,
    };

    eprintln!(
        "blocks: {:?}",
        canonical
            .blocks()
            .iter()
            .map(|b| (b.id().bci(), b.end_bci()))
            .collect::<Vec<_>>()
    );
    eprintln!(
        "handlers: {:?}",
        code.exception_handlers
            .iter()
            .map(|r| (r.ordinal, r.start_bci, r.end_bci, r.handler_bci))
            .collect::<Vec<_>>()
    );

    // The loop header: the first natural-loop header in the walk's order.
    let header_node = (0..view.len())
        .find(|node| view.is_loop_header(*node))
        .expect("a loop header");
    let header = view.id_of(header_node).expect("header id").clone();
    eprintln!("header_node={header_node} header_bci={}", header.bci());
    let loop_of = view.loop_entered_at(header_node).expect("loop fact");
    let blocks = loop_of.blocks().clone();
    eprintln!(
        "natural blocks: {:?}",
        blocks.iter().copied().collect::<Vec<_>>()
    );
    let exits = gate_walker.loop_exit_nodes(&blocks);
    eprintln!(
        "exits: {:?}",
        exits
            .iter()
            .filter_map(|n| view.id_of(*n).map(|id| id.bci()))
            .collect::<Vec<_>>()
    );
    let outside_node = view
        .successors(header_node)
        .into_iter()
        .find(|node| !blocks.contains(node))
        .expect("outside successor");
    let exit_node = outside_node;
    let outside_id = view.id_of(exit_node).expect("outside id").clone();
    eprintln!("exit_node={exit_node} exit_bci={}", outside_id.bci());
    let continue_target = header_node;
    eprintln!("continue_target(header fallback)={continue_target}");

    // The attach happens in the named context: the try's composed-prefix arm sets the rows
    // before the loop walks, so the gate-level probe reads the same frame.
    let try_node = header_node;
    let frame = super::Frame {
        own_try: Some(try_node),
        named_catch_rows: Some(std::sync::Arc::new(std::collections::BTreeSet::from([0]))),
        ..super::Frame::default()
    };
    let routes = gate_walker
        .loop_break_body_candidate_routes(header_node, &blocks, &exits, Some(exit_node), &frame)
        .expect("candidate routes are bounded");
    eprintln!("candidate routes: {}", routes.len());
    for candidate in &routes {
        eprintln!(
            "  route branch={} entry={} stay={} exit={} owners={:?}",
            candidate.branch,
            candidate.entry,
            candidate.stay,
            candidate.exit,
            candidate.owners.iter().copied().collect::<Vec<_>>()
        );
    }
    let terminal_returns = gate_walker
        .loop_terminal_returns(&blocks, Some(exit_node), &frame)
        .expect("terminal returns are bounded");
    eprintln!(
        "terminal_returns: {:?}",
        terminal_returns.iter().copied().collect::<Vec<_>>()
    );
    let for_header = gate_walker
        .prove_for_header(
            &header,
            header_node,
            &blocks,
            &terminal_returns,
            &std::collections::BTreeSet::new(),
        )
        .expect("for-header proof is bounded");
    eprintln!(
        "for_header: {:?}",
        for_header
            .as_ref()
            .map(|f| (f.slot, f.init_bci, f.update_bci))
    );
}
