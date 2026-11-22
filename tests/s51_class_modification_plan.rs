//! Standalone end-to-end acceptance of S5-6.1 (`tests/s51_class_modification_plan.rs`): the
//! class-source modification plan commits one assembled text as an atomic unit — byte-identical
//! under every evidence selection — while the physical layer underneath keeps every fact it
//! always held, and a budget stop never publishes a half-hidden presentation.
//!
//! Four anchors, each through the public `Engine` surface only:
//!
//! 1. a morphed array-constructor host (renamed classes/methods/interface, a different array
//!    element type, leading statements in the members around the method reference, non-trivial
//!    runtime values): one committed text recompiles and prints the original stdout
//!    byte-for-byte, the synthetic `lambda$…` helper stays out of the text yet keeps its
//!    physical method record, recovery artifact, method-local source map and its queryable
//!    call sites; a companion whose inline proof cannot close keeps its visible declaration
//!    and call site without any omission;
//! 2. a morphed assert-sugar host (renamed methods, leading statements, bare and message-bearing
//!    guards with side-effect ordering): one committed text recompiles and prints the original
//!    `(stdout, success)` pair in both assertion states, `$assertionsDisabled` and `<clinit>`
//!    stay physically recorded and queryable; a mixed host keeps everything physical,
//!    all-or-nothing;
//! 3. the committed double-brace fixture's derived ranges sit inside the final class text, on
//!    char boundaries, and spell the allocation expression — under all three evidence modes;
//! 4. a package of unrelated classes: the plan decodes exactly the target class's own bodies,
//!    and a one-body budget stops on `MethodBodies` with exactly one decode and no partial
//!    assert hiding.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Helpers: javac/java conventions and the public Engine entries.
// ---------------------------------------------------------------------------

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new(label: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-s51-{label}-{}-{nonce}-{}",
            std::process::id(),
            NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("a private compilation directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn jar_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut zip = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = zip
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        zip.finish().unwrap();
    }
    output.into_inner()
}

/// Writes the sources into a private directory, compiles them all with one
/// `javac --release 8 -g:none` run, and answers `(jar bytes, compiled entries)` where every
/// entry is `(internal name with `.class`, class-file bytes)`.
fn compile_unit<S: AsRef<str>, T: AsRef<str>>(
    label: &str,
    sources: &[(S, T)],
) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let temp = TestDirectory::new(label);
    let mut files = Vec::new();
    for (name, source) in sources {
        let file = format!("{}.java", name.as_ref());
        std::fs::write(temp.path().join(&file), source.as_ref())
            .expect("a fixture source is written");
        files.push(file);
    }
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none"])
        .args(&files)
        .current_dir(temp.path())
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut owned = Vec::new();
    let mut directories = vec![temp.path().to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).expect("the directory reads") {
            let entry = entry.expect("the directory entry reads");
            if entry.file_type().unwrap().is_dir() {
                directories.push(entry.path());
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("class") {
                continue;
            }
            let name = path
                .strip_prefix(temp.path())
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let bytes = std::fs::read(&path).expect("the class file reads");
            owned.push((name, bytes));
        }
    }
    let entries = owned
        .iter()
        .map(|(name, bytes)| (name.as_bytes() as &[u8], bytes.as_slice()))
        .collect::<Vec<_>>();
    (jar_of(&entries), owned)
}

/// Runs one class of one classpath root with extra JVM arguments, answering
/// `(stdout, exited normally)`. An `AssertionError` is a failure the caller compares by its
/// exit, never by the stack text it prints.
fn run_class(classpath: &Path, class: &str, extra: &[&str]) -> (String, bool) {
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .args(extra)
        .arg(class)
        .output()
        .expect("java runs");
    (
        String::from_utf8(run.stdout).expect("the run prints text"),
        run.status.success(),
    )
}

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(jar: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget())
        .expect("the jar opens as a snapshot")
}

fn class_source_request(snapshot: &ArtifactSnapshot, class: &str) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    }
}

/// The three evidence selections every anchor commits under.
fn evidence_modes() -> [RecoveryEvidenceRequest; 3] {
    [
        RecoveryEvidenceRequest::essential(),
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        RecoveryEvidenceRequest::all(),
    ]
}

fn run_class_source(
    snapshot: &ArtifactSnapshot,
    class: &str,
    evidence: &RecoveryEvidenceRequest,
    budget: &mut Budget,
) -> ClassSourceReport {
    match Engine::new().class_source_with_evidence(
        slice::from_ref(snapshot),
        &class_source_request(snapshot, class),
        evidence,
        budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("one class answers one class-source request: {other:?}"),
    }
}

/// The class-source report of one named class under the task-default budget.
fn source_of(
    snapshot: &ArtifactSnapshot,
    class: &str,
    evidence: &RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let mut budget = budget();
    run_class_source(snapshot, class, evidence, &mut budget)
}

/// The consumers of one symbol, as the report writes them.
fn mentions_symbol(
    snapshot: &ArtifactSnapshot,
    target: SymbolRef,
    kinds: &[ConsumerKind],
) -> QueryReport {
    let request = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol { value: target },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema {
            version: 1,
            kinds: kinds.iter().copied().collect(),
        },
        max_items: 0,
        cursor: None,
    };
    let mut budget = budget();
    Engine::new()
        .query(snapshot, &request, &mut budget)
        .expect("the query returns a report")
}

/// The items whose source is a code location: the mentions a body's own instruction makes.
fn code_items(report: &QueryReport) -> Vec<&XrefItem> {
    report
        .items
        .iter()
        .filter(|item| matches!(item.source.location, Location::Code { .. }))
        .collect()
}

fn method_record<'a>(report: &'a ClassSourceReport, name: &[u8]) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name)
        .unwrap_or_else(|| {
            panic!(
                "no method `{}` in the report",
                String::from_utf8_lossy(&name)
            )
        })
}

fn method_recovery(method: &ClassSourceMethod) -> &RecoveryReport {
    match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!(
            "`{}` was not recovered: {other:?}",
            String::from_utf8_lossy(&method.item.name.raw().0)
        ),
    }
}

fn field_record<'a>(report: &'a ClassSourceReport, name: &[u8]) -> &'a ClassSourceField {
    report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == name)
        .unwrap_or_else(|| {
            panic!(
                "no field `{}` in the report",
                String::from_utf8_lossy(&name)
            )
        })
}

// ---------------------------------------------------------------------------
// Fixtures.
// ---------------------------------------------------------------------------

/// The SAM interface and the morphed host: renamed everything, a different array element type,
/// non-trivial runtime values, and leading side-effect statements in the members around the
/// method reference, which shift every pool entry, method-table position and attribute offset
/// the site's bytes sit behind. The method-reference member itself is the immediate
/// one-statement return the array-constructor admission requires (`program.stmts == 1`): a
/// statement placed before that return is a real boundary of the projection and falls to the
/// lambda-inline channel instead, so the morph shifts the offsets around the site rather than
/// inside its own return statement.
const GRID_FACTORY_SOURCE: &str = "interface GridFactory { long[] alloc(Integer size); }\n";

const MORPHED_ARRAY_HOST_SOURCE: &str = r#"public class MorphedArrayHost {
    static long probe() {
        int base = 2 * 3;
        long[] grid = allocGrid(base + 1);
        grid[0] = (long) base;
        return grid[0] + grid.length;
    }
    static GridFactory allocGrid() { return long[]::new; }
    static long[] allocGrid(Integer size) {
        int rounded = size - 1;
        return allocGrid().alloc(rounded + 1);
    }
    public static void main(String[] args) {
        int printed = 0;
        System.out.println(probe());
        System.out.println(allocGrid(5).length + printed);
    }
}
"#;

/// The negative control: the block-bodied lambda companion cannot close as an inline body (a
/// two-statement helper has no single-return inline form), so the channel retains the
/// companion whole — a visible declaration beside its call site — instead of hiding it. No
/// partial hiding: nothing is omitted, and the physical method record keeps javac's raw name.
const MORPHED_RAW_ARRAY_HOST_SOURCE: &str = r#"public class MorphedRawArrayHost {
    static java.util.function.Supplier<long[]> rawGrid(int length) {
        return () -> {
            int width = length + 1;
            return new long[width];
        };
    }
    public static void main(String[] args) {
        System.out.println(rawGrid(4).get().length);
    }
}
"#;

/// The morphed assert host: renamed methods, leading statements shifting BCIs, one bare guard
/// and one message-bearing guard whose detail must evaluate only on the failure path, and a
/// `main` that prints deterministically under both assertion states.
const MORPHED_ASSERT_HOST_SOURCE: &str = r#"public class MorphedAssertHost {
    private static int guardCalls;
    private static int detailCalls;
    private static boolean guard(int value) {
        guardCalls++;
        return value > 0;
    }
    private static String detail(int value) {
        detailCalls++;
        return "bad:" + value;
    }
    static String checked(int value) {
        int shifted = value << 1;
        assert guard(shifted) : detail(shifted);
        return guardCalls + "|" + detailCalls;
    }
    static int bare(int value) {
        int stepped = value - 3;
        assert stepped != 0;
        return stepped;
    }
    public static void main(String[] args) {
        System.out.println(checked(1));
        System.out.println(bare(2));
        try {
            System.out.println(checked(-1));
        } catch (AssertionError error) {
            System.out.println("caught:" + guardCalls + "|" + detailCalls);
        }
        System.out.println(bare(-9));
    }
}
"#;

/// The negative control: `disjunct`'s nested lowering cannot fold alongside `plain`'s bare
/// guard, so the whole class stays physical, all-or-nothing.
const MORPHED_MIXED_ASSERT_HOST_SOURCE: &str = r#"public class MorphedMixedAssertHost {
    static void disjunct(boolean a, boolean b) {
        assert a || b;
    }
    static void plain(boolean flag) {
        assert flag;
    }
    public static void main(String[] args) {
        disjunct(true, false);
        plain(true);
        System.out.println("mixed-ok");
    }
}
"#;

/// One unrelated package member: three methods with bodies, none of which the plan has any
/// reason to decode.
fn unrelated_source(index: usize) -> String {
    format!(
        "class Unrelated{index} {{\n    int alpha(int value) {{ return value + {index}; }}\n    int beta(int value) {{ return alpha(value) * 2; }}\n    int gamma(int value) {{ return beta(value) - 1; }}\n}}\n"
    )
}

// The committed double-brace fixture, both compilation legs, exactly as
// `tests/double_brace_capture.rs` loads them.
const DB_V23_ROOT: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v23/DB.class");
const DB_V23_ONE: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v23/DB$1.class");
const DB_V23_TWO: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v23/DB$2.class");
const DB_V8_ROOT: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v8/DB.class");
const DB_V8_ONE: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v8/DB$1.class");
const DB_V8_TWO: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v8/DB$2.class");

fn double_brace_legs() -> [(&'static str, &'static [u8], &'static [u8], &'static [u8]); 2] {
    [
        ("v23", DB_V23_ROOT, DB_V23_ONE, DB_V23_TWO),
        ("v8", DB_V8_ROOT, DB_V8_ONE, DB_V8_TWO),
    ]
}

// ---------------------------------------------------------------------------
// Anchor 1: the morphed array-constructor host.
// ---------------------------------------------------------------------------

#[test]
fn morphed_array_helper_commits_atomically_recompiles_and_preserves_physical_facts_and_query() {
    let (jar, _) = compile_unit(
        "array-morph",
        &[
            ("GridFactory", GRID_FACTORY_SOURCE),
            ("MorphedArrayHost", MORPHED_ARRAY_HOST_SOURCE),
        ],
    );

    // The original class runs and prints non-trivial values.
    let jar_path = TestDirectory::new("array-morph-run");
    std::fs::write(jar_path.path().join("family.jar"), &jar).expect("the jar is written");
    let original = run_class(&jar_path.path().join("family.jar"), "MorphedArrayHost", &[]);
    assert!(original.1, "the original class runs cleanly");
    assert_eq!(
        original.0, "13\n5\n",
        "the morphed host prints its own non-trivial values"
    );

    let snapshot = open(&jar);
    let reports: Vec<ClassSourceReport> = evidence_modes()
        .iter()
        .map(|evidence| source_of(&snapshot, "MorphedArrayHost", evidence))
        .collect();

    // One committed text: byte-identical under every evidence selection.
    assert_eq!(reports[0].text, reports[1].text);
    assert_eq!(reports[1].text, reports[2].text);
    let committed = &reports[0].text;

    for (index, report) in reports.iter().enumerate() {
        let map_requested = index > 0;
        // The text projects the method reference and hides the synthetic helper entirely.
        assert!(
            report.text.contains("long[]::new"),
            "mode {index}: the assembled source projects the array constructor:\n{}",
            report.text
        );
        assert!(
            !report.text.contains("lambda$"),
            "mode {index}: the synthetic helper is hidden from the text:\n{}",
            report.text
        );

        // The physical layer keeps the helper's method record, its own recovery artifact and —
        // when requested — its method-local source map.
        let helper = method_record(report, b"lambda$allocGrid$0");
        let recovery = method_recovery(helper);
        assert!(
            !recovery.text.is_empty(),
            "mode {index}: the helper keeps its physical recovery artifact:\n{}",
            recovery.text
        );
        assert!(
            report
                .projection_inputs
                .omitted_methods
                .contains(&helper.item.index),
            "mode {index}: the omitted helper is anchored to its physical index:\n{:?}",
            report.projection_inputs.omitted_methods
        );
        if map_requested {
            assert!(
                !recovery.source_map.is_empty(),
                "mode {index}: the helper's method-local source map is materialized"
            );
        }

        // The physical query still finds the helper's call sites.
        let target = SymbolRef::Method {
            owner: JvmBytes(b"MorphedArrayHost".to_vec()),
            name: JvmBytes(helper.item.name.raw().0.to_vec()),
            descriptor: JvmBytes(helper.item.identity.descriptor.0.clone()),
        };
        let query = mentions_symbol(
            &snapshot,
            target,
            &[ConsumerKind::Invocation, ConsumerKind::Bootstrap],
        );
        assert!(
            !query.items.is_empty(),
            "mode {index}: the physical query still finds the hidden helper's callers"
        );
    }

    // The committed text plus the SAM declaration recompiles and runs as the original.
    let commit = TestDirectory::new("array-morph-commit");
    std::fs::write(commit.path().join("MorphedArrayHost.java"), committed)
        .expect("the committed text is written unchanged");
    std::fs::write(commit.path().join("GridFactory.java"), GRID_FACTORY_SOURCE)
        .expect("the SAM declaration is written");
    let recompiled = Command::new("javac")
        .args(["--release", "8", "-g:none"])
        .arg("MorphedArrayHost.java")
        .arg("GridFactory.java")
        .current_dir(commit.path())
        .output()
        .expect("javac runs");
    assert!(
        recompiled.status.success(),
        "javac rejected the committed text:\n{}\n{}",
        committed,
        String::from_utf8_lossy(&recompiled.stderr)
    );
    let recovered = run_class(commit.path(), "MorphedArrayHost", &[]);
    assert_eq!(
        recovered.0, original.0,
        "the recommitted program prints the original stdout byte-for-byte"
    );
    assert!(recovered.1);

    // Negative control: a companion whose inline proof cannot close keeps its visible
    // declaration and its call site — no omission, no partial hiding — while the physical
    // method record keeps javac's raw name.
    let (raw_jar, _) = compile_unit(
        "array-morph-raw",
        &[("MorphedRawArrayHost", MORPHED_RAW_ARRAY_HOST_SOURCE)],
    );
    let raw_snapshot = open(&raw_jar);
    let raw_report = source_of(
        &raw_snapshot,
        "MorphedRawArrayHost",
        &RecoveryEvidenceRequest::all(),
    );
    assert!(
        raw_report.text.contains("lambda$rawGrid$0$jarde"),
        "the companion stays visible under its re-spelled name:\n{}",
        raw_report.text
    );
    assert!(
        !raw_report.text.contains("omitted physical lambda helper"),
        "nothing was hidden:\n{}",
        raw_report.text
    );
    assert!(
        !raw_report.text.contains("::new"),
        "no array-constructor projection happened:\n{}",
        raw_report.text
    );
    assert!(raw_report.projection_inputs.omitted_methods.is_empty());
    assert!(raw_report.projection_inputs.hidden_fields.is_empty());
    let raw_helper = method_record(&raw_report, b"lambda$rawGrid$0");
    method_recovery(raw_helper);
}
// ---------------------------------------------------------------------------
// Anchor 2: the morphed assert-sugar host.
// ---------------------------------------------------------------------------

#[test]
fn morphed_assert_sugar_commits_atomically_recompiles_both_ea_modes_and_preserves_physical_query() {
    let (jar, _) = compile_unit(
        "assert-morph",
        &[("MorphedAssertHost", MORPHED_ASSERT_HOST_SOURCE)],
    );
    let jar_path = TestDirectory::new("assert-morph-run");
    std::fs::write(jar_path.path().join("family.jar"), &jar).expect("the jar is written");
    let jar_file = jar_path.path().join("family.jar");

    // The original class prints its own deterministic output under both assertion states.
    let original_default = run_class(&jar_file, "MorphedAssertHost", &[]);
    let original_ea = run_class(&jar_file, "MorphedAssertHost", &["-ea"]);
    assert!(original_default.1);
    assert!(original_ea.1);
    assert_eq!(
        original_default.0, "0|0\n-1\n0|0\n-12\n",
        "the disabled state skips every guard"
    );
    assert_eq!(
        original_ea.0, "1|0\n-1\ncaught:2|1\n-12\n",
        "the enabled state counts the guard and evaluates the detail only on the failure path"
    );

    let snapshot = open(&jar);
    let reports: Vec<ClassSourceReport> = evidence_modes()
        .iter()
        .map(|evidence| source_of(&snapshot, "MorphedAssertHost", evidence))
        .collect();

    // One committed text, byte-identical under every evidence selection.
    assert_eq!(reports[0].text, reports[1].text);
    assert_eq!(reports[1].text, reports[2].text);
    let committed = &reports[0].text;

    for (index, report) in reports.iter().enumerate() {
        // Both guards present as assert statements — the side-effect-bearing message with its
        // detail call in place, the bare guard as its own comparison — and every synthetic
        // layer is gone from the text.
        let folded: Vec<String> = report
            .text
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| line.starts_with("assert ") && line.ends_with(";"))
            .collect();
        assert_eq!(
            folded.len(),
            2,
            "mode {index}: both guards fold as assert statements:\n{}",
            report.text
        );
        assert!(
            folded
                .iter()
                .any(|line| line.starts_with("assert guard(") && line.contains(" : detail(")),
            "mode {index}: the message-bearing guard folds with its detail call:\n{folded:?}"
        );
        assert!(
            folded.iter().any(|line| line.ends_with("!= 0;")),
            "mode {index}: the bare guard folds as its own comparison:\n{folded:?}"
        );
        assert!(
            !report.text.contains("$assertionsDisabled"),
            "mode {index}: the switch field is hidden from the text:\n{}",
            report.text
        );
        assert!(
            !report.text.contains("static {"),
            "mode {index}: the initializer is hidden from the text:\n{}",
            report.text
        );

        // The physical layer keeps the field and its record index, the `<clinit>` record with
        // its own recovery outcome, and every method's outcome.
        let switch_field = field_record(report, b"$assertionsDisabled");
        assert!(
            report.projection_inputs.hidden_fields == vec![switch_field.item.index],
            "mode {index}: the hidden field is anchored to its physical index:\n{:?}",
            report.projection_inputs.hidden_fields
        );
        let clinit = method_record(report, b"<clinit>");
        method_recovery(clinit);
        assert!(
            report
                .projection_inputs
                .omitted_methods
                .contains(&clinit.item.index),
            "mode {index}: the empty `<clinit>` is omitted from the text:\n{:?}",
            report.projection_inputs.omitted_methods
        );
        for method in &report.methods {
            assert!(
                matches!(method.outcome, ClassSourceOutcome::Recovered { .. }),
                "mode {index}: `{}` keeps its physical recovery outcome",
                String::from_utf8_lossy(&method.item.name.raw().0)
            );
        }

        // The physical query still finds every reader and the writer of the switch field.
        let query = mentions_symbol(
            &snapshot,
            SymbolRef::Field {
                owner: JvmBytes(b"MorphedAssertHost".to_vec()),
                name: JvmBytes(b"$assertionsDisabled".to_vec()),
                descriptor: JvmBytes(b"Z".to_vec()),
            },
            &[ConsumerKind::Field],
        );
        let readers_and_writer = code_items(&query);
        assert_eq!(
            readers_and_writer.len(),
            3,
            "mode {index}: two guard reads and the initializer write stay queryable"
        );
        let mut write_sites = 0;
        for item in &readers_and_writer {
            let Location::Code { method, .. } = &item.source.location else {
                panic!("every filtered item is a code location")
            };
            let name = &method.name.0;
            match item.operation {
                XrefOperation::GetStatic => {
                    assert!(
                        name == b"checked" || name == b"bare",
                        "mode {index}: a guard read names its guarded method, got `{}`",
                        String::from_utf8_lossy(&name)
                    );
                }
                XrefOperation::PutStatic => {
                    write_sites += 1;
                    assert!(
                        name == b"<clinit>",
                        "mode {index}: the field write stays in `<clinit>`, got `{}`",
                        String::from_utf8_lossy(&name)
                    );
                }
                other => panic!(
                    "mode {index}: the field is touched by a getstatic/putstatic pair, got {other:?}"
                ),
            }
        }
        assert_eq!(
            write_sites, 1,
            "mode {index}: exactly one initializer write"
        );
    }

    // The committed text recompiles unchanged (`// jarde:` lines are Java comments) and prints
    // the original `(stdout, success)` pair in both assertion states.
    let commit = TestDirectory::new("assert-morph-commit");
    std::fs::write(commit.path().join("MorphedAssertHost.java"), committed)
        .expect("the committed text is written unchanged");
    let recompiled = Command::new("javac")
        .args(["--release", "8", "-g:none"])
        .arg("MorphedAssertHost.java")
        .current_dir(commit.path())
        .output()
        .expect("javac runs");
    assert!(
        recompiled.status.success(),
        "javac rejected the committed text:\n{}\n{}",
        committed,
        String::from_utf8_lossy(&recompiled.stderr)
    );
    let recovered_default = run_class(commit.path(), "MorphedAssertHost", &[]);
    let recovered_ea = run_class(commit.path(), "MorphedAssertHost", &["-ea"]);
    assert_eq!(recovered_default, original_default);
    assert_eq!(recovered_ea, original_ea);

    // Negative control: one guard that cannot fold alongside one that can keeps the whole
    // class physical — all-or-nothing, zero partial hiding.
    let (mixed_jar, _) = compile_unit(
        "assert-morph-mixed",
        &[("MorphedMixedAssertHost", MORPHED_MIXED_ASSERT_HOST_SOURCE)],
    );
    let mixed_snapshot = open(&mixed_jar);
    let mixed = source_of(
        &mixed_snapshot,
        "MorphedMixedAssertHost",
        &RecoveryEvidenceRequest::all(),
    );
    assert!(
        mixed
            .text
            .contains("if (!MorphedMixedAssertHost.$assertionsDisabled) {"),
        "the guards keep their physical lowering:\n{}",
        mixed.text
    );
    assert!(
        mixed.text.contains("desiredAssertionStatus"),
        "the initializer keeps its physical line:\n{}",
        mixed.text
    );
    assert!(
        !mixed.text.contains("\n        assert "),
        "no member folds alone:\n{}",
        mixed.text
    );
    assert!(mixed.projection_inputs.hidden_fields.is_empty());
    assert!(mixed.projection_inputs.omitted_methods.is_empty());
}

// ---------------------------------------------------------------------------
// Anchor 3: the committed double-brace fixture's derived ranges.
// ---------------------------------------------------------------------------

#[test]
fn double_brace_multi_allocation_derived_ranges_match_final_class_text_and_evidence_modes() {
    for (label, root, one, two) in double_brace_legs() {
        let snapshot = open(&jar_of(&[
            (b"DB.class", root),
            (b"DB$1.class", one),
            (b"DB$2.class", two),
        ]));
        let reports: Vec<ClassSourceReport> = evidence_modes()
            .iter()
            .map(|evidence| source_of(&snapshot, "DB", evidence))
            .collect();

        // One committed text under every evidence selection.
        assert_eq!(reports[0].text, reports[1].text, "{label}");
        assert_eq!(reports[1].text, reports[2].text, "{label}");
        let committed = &reports[0].text;

        for (index, report) in reports.iter().enumerate() {
            let derived = match &report.anonymous_interface_projection {
                ClassSourceAnonymousInterfaceProjection::Projected { derived } => derived,
                other => {
                    panic!("{label} mode {index}: both allocation points project, got {other:?}")
                }
            };
            assert!(
                derived.len() >= 2,
                "{label} mode {index}: both allocation points carry a derived range"
            );
            for range in derived {
                assert!(
                    range.start < range.end && range.end <= report.text.len(),
                    "{label} mode {index}: the derived range sits inside the committed text"
                );
                assert!(
                    report.text.is_char_boundary(range.start)
                        && report.text.is_char_boundary(range.end),
                    "{label} mode {index}: the derived range lands on char boundaries"
                );
                let spelled = &report.text[range.start..range.end];
                assert!(
                    spelled.starts_with("new java.util.ArrayList()"),
                    "{label} mode {index}: the range opens at the allocation:\n{spelled}"
                );
                assert!(
                    spelled.ends_with("}"),
                    "{label} mode {index}: the range closes at the initializer's brace:\n{spelled}"
                );
            }
            assert!(
                report.text.contains("new java.util.ArrayList() {"),
                "{label} mode {index}: the committed text carries the double-brace form:\n{}",
                report.text
            );
        }

        // The physical companions remain queryable on both channels.
        for companion in ["DB$1", "DB$2"] {
            let child = source_of(&snapshot, companion, &RecoveryEvidenceRequest::essential());
            assert!(
                !child.text.is_empty(),
                "{label}: `{companion}` still presents its own physical class"
            );
            let query = mentions_symbol(
                &snapshot,
                SymbolRef::Class {
                    owner: JvmBytes(companion.as_bytes().to_vec()),
                },
                &[ConsumerKind::Type, ConsumerKind::Invocation],
            );
            assert!(
                !query.items.is_empty(),
                "{label}: `{companion}` is still a queryable physical symbol"
            );
        }
        let _ = committed;
    }
}

// ---------------------------------------------------------------------------
// Anchor 4: unrelated package members and the budget stop.
// ---------------------------------------------------------------------------

#[test]
fn class_source_plan_never_decodes_unrelated_package_bodies_or_bodies_after_budget_stop() {
    let mut sources: Vec<(String, String)> = vec![(
        "MorphedAssertHost".to_owned(),
        MORPHED_ASSERT_HOST_SOURCE.to_owned(),
    )];
    for index in 0..8 {
        sources.push((format!("Unrelated{index}"), unrelated_source(index)));
    }
    let (jar, _) = compile_unit("plan-budget", &sources);
    let snapshot = open(&jar);

    // The default budget decodes exactly the target class's own bodies: the usage counter is
    // one cumulative snapshot of the whole request, so any unrelated decode would push it
    // above the target's own count.
    let full = source_of(
        &snapshot,
        "MorphedAssertHost",
        &RecoveryEvidenceRequest::essential(),
    );
    assert!(
        full.methods
            .iter()
            .all(|method| matches!(method.outcome, ClassSourceOutcome::Recovered { .. })),
        "every declared body decoded and recovered:\n{}",
        full.text
    );
    assert_eq!(
        full.usage.method_bodies,
        full.methods.len() as u64,
        "zero body decodes outside the target class's own method table"
    );

    // A one-body budget decodes exactly one body, stops on `MethodBodies`, and publishes no
    // partial assert hiding: the all-or-nothing proof never ran.
    let mut limited =
        task_budget(&[BudgetOverride::MethodBodies { limit: 1 }]).expect("a bounded budget");
    let stopped = run_class_source(
        &snapshot,
        "MorphedAssertHost",
        &RecoveryEvidenceRequest::essential(),
        &mut limited,
    );
    assert_eq!(
        stopped.usage.method_bodies, 1,
        "no extra body is decoded on the way to or during the stop"
    );
    assert!(
        !matches!(stopped.execution, ExecutionReport::Complete { .. }),
        "the request states its own stop: {:?}",
        stopped.execution
    );
    assert!(stopped.projection_inputs.hidden_fields.is_empty());
    assert!(stopped.projection_inputs.omitted_methods.is_empty());
}
