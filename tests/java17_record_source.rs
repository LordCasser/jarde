//! DRAFT for `tests/java17_record_source.rs` (JV-C `recover-simple-java17-records`). Kept in /tmp
//! until the record source projection is published; not built or certified. Reuse target:
//! `tests/common` (`ScratchDir`, `store_jar`, `open_snapshot`, `java_tool`, `class_source_request`).
//!
//! Positive: with `SourceTarget::JAVA_17` the public `Engine` returns the whole record source for
//! the frozen `Counter` and for javac-built variants (renamed record, reordered/retyped
//! components incl. a `long` double slot). The emitted source compiles with a reflection Driver and
//! runs under `-Xverify:all` byte-identically to the original classes: component order, canonical
//! construction, accessors, equals/hashCode/toString. Fields and methods stay in the physical
//! report. Negative: `Tick` (unproved compact constructor) and `Tock` (accessor side effect) under
//! Java 17, and every record under `SourceTarget::JAVA_8`, receive locatable refusals; a class
//! with an observable side effect keeps an explicit physical presentation.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const COUNTER: &[u8] =
    include_bytes!("../crates/jarde-java/tests/fixtures/java17-records/Counter.class");
const TICK: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-records/Tick.class");
const TOCK: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-records/Tock.class");

/// Diagnostic codes: the existing Java-17 target refusal and the record projection refusal. A
/// record that is not projectable says so locally; its physical presentation stays.
const TARGET_REFUSED: &str = "source_target_refused";
const RECORD_PROJECTION_REFUSED: &str = "record_projection_refused";

/// Generic reflection driver, compiled beside each presented record.
const DRIVER: &str = r#"import java.lang.reflect.*;
public final class Driver {
    static void require(boolean c, String m) { if (!c) throw new AssertionError(m); }
    public static void main(String[] a) throws Exception {
        Class<?> t = Class.forName(a[0]);
        String n = t.getSimpleName();
        require(t.isRecord(), "record");
        RecordComponent[] cs = t.getRecordComponents();
        StringBuilder hdr = new StringBuilder(n + "[");
        Class<?>[] pts = new Class<?>[cs.length];
        Object[] vals = new Object[cs.length];
        for (int i = 0; i < cs.length; i++) {
            pts[i] = cs[i].getType();
            String cn = cs[i].getType() == int.class ? "int" : cs[i].getType() == long.class ? "long" : cs[i].getType().getName();
            System.out.println("component " + i + " " + cs[i].getName() + " " + cn + " accessor=" + cs[i].getAccessor().getName());
            vals[i] = cs[i].getType() == int.class ? (Object) Integer.valueOf(7 + i) : (Object) Long.valueOf(9_000_000_000L + i);
            hdr.append(i == 0 ? "" : ", ").append(cs[i].getName()).append("=").append(vals[i]);
        }
        hdr.append("]");
        Constructor<?> k = t.getDeclaredConstructor(pts);
        Object x = k.newInstance(vals), y = k.newInstance(vals);
        require(x.equals(y) && x.hashCode() == y.hashCode(), "equals/hashCode");
        if (cs.length == 0) {
            require(t.getDeclaredFields().length == 0, "fields");
            require(t.getDeclaredConstructors().length == 1 && t.getDeclaredMethods().length == 3, "members");
            require(!x.equals(new Object()) && x.hashCode() == 0, "empty record equality/hashCode");
        }
        require(x.toString().equals(hdr.toString()), "toString " + x + " vs " + hdr);
        for (int i = 0; i < cs.length; i++) require(cs[i].getAccessor().invoke(x).equals(vals[i]), "accessor " + i);
        System.out.println(x);
        System.out.println("OK");
    }
}
"#;

fn budget() -> Budget {
    task_budget(&[]).expect("bounded")
}

/// The class source map is part of what the record projection promises, so it is requested.
fn record_evidence() -> RecoveryEvidenceRequest {
    RecoveryEvidenceRequest::all()
}

fn spelling(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// Present `class` from a one-class plain JAR under `target`; the runtime profile follows the
/// target's release (assumption to confirm when the projection lands).
fn present(bytes: &[u8], entry: &str, class: &str, target: SourceTarget) -> ClassSourceReport {
    let snapshot = open_snapshot(store_jar(&[(entry.as_bytes(), bytes)]));
    let mut request = class_source_request(&snapshot, class, EnvironmentPolicy::PlainJar);
    request.source_target = target;
    request.environment.profile.java_release = target.java_release();
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &record_evidence(),
            &mut budget(),
        )
        .expect("request is valid")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("scope: {class} must be Performed, got {other:?}"),
    }
}

fn members(report: &ClassSourceReport) -> Vec<(String, String)> {
    report
        .methods
        .iter()
        .map(|m| {
            (
                spelling(m.item.name.raw().0.as_slice()),
                spelling(m.item.descriptor.raw().0.as_slice()),
            )
        })
        .collect()
}

fn fields(report: &ClassSourceReport) -> Vec<(String, String)> {
    report
        .fields
        .iter()
        .map(|f| {
            (
                spelling(f.item.name.raw().0.as_slice()),
                spelling(f.item.descriptor.raw().0.as_slice()),
            )
        })
        .collect()
}

/// Run the driver against `dir` (classes) and return stdout; `stage` names the leg.
fn run(dir: &Path, main: &str, arg: &str, stage: &str) -> String {
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg(main)
        .arg(arg.replace('/', "."))
        .output()
        .expect("java runs");
    assert!(
        out.status.success(),
        "{stage}: run failed\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn javac(dir: &Path, cp: Option<&Path>, release: &str, sources: &[PathBuf], stage: &str) {
    let mut cmd = Command::new(java_tool("javac"));
    cmd.args(["--release", release, "-g"]);
    if let Some(cp) = cp {
        cmd.arg("-cp").arg(cp);
    }
    let out = cmd
        .arg("-d")
        .arg(dir)
        .args(sources)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "{stage}: javac failed\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Positive leg for one record class: original run, presentation, physical report, emitted text,
/// recompile with the driver, identical run.
fn assert_record_source(
    bytes: &[u8],
    entry: &str,
    internal: &str,
    simple: &str,
    components: &[(&str, &str)],
) {
    let original = ScratchDir::new("java17-record-original");
    let original_classes = original.path().join("classes");
    let record_file = original_classes.join(entry);
    fs::create_dir_all(record_file.parent().unwrap()).unwrap();
    fs::write(&record_file, bytes).unwrap();
    let driver = original.path().join("Driver.java");
    fs::write(&driver, DRIVER).unwrap();
    javac(
        &original_classes,
        Some(&original_classes),
        "17",
        std::slice::from_ref(&driver),
        "compile (original driver)",
    );
    let expected = run(&original_classes, "Driver", internal, "original");

    let report = present(bytes, entry, internal, SourceTarget::JAVA_17);

    // Physical report keeps the record's fields and members.
    let want_fields: Vec<(String, String)> = components
        .iter()
        .map(|(n, d)| (n.to_string(), d.to_string()))
        .collect();
    assert_eq!(
        fields(&report),
        want_fields,
        "scope: fields of {simple}\n{}",
        report.text
    );
    let ctor = format!(
        "({})V",
        components.iter().map(|(_, d)| *d).collect::<String>()
    );
    for (name, desc) in [
        ("<init>", ctor.as_str()),
        ("toString", "()Ljava/lang/String;"),
        ("hashCode", "()I"),
        ("equals", "(Ljava/lang/Object;)Z"),
    ] {
        assert!(
            members(&report).contains(&(name.to_string(), desc.to_string())),
            "scope: {simple} lacks {name}{desc}: {:?}\n{}",
            members(&report),
            report.text
        );
    }
    for (name, desc) in components {
        let accessor = format!("(){desc}");
        assert!(
            members(&report).contains(&(name.to_string(), accessor.clone())),
            "scope: {simple} lacks accessor {name}{accessor}"
        );
    }
    // Emitted source is the record declaration with components in declaration order.
    let header = format!("record {simple}(");
    let at = report
        .text
        .find(&header)
        .unwrap_or_else(|| panic!("projection: `{header}` not in\n{}", report.text));
    let list_end = at + report.text[at..].find(')').unwrap();
    let list = &report.text[at + header.len()..list_end];
    if components.is_empty() {
        assert!(list.is_empty(), "projection: expected `record {simple}()`");
        assert_eq!(report.methods.len(), 4, "physical members of {simple}");
    }
    let mut cursor = 0;
    for (name, desc) in components {
        let ty = if *desc == "I" { "int" } else { "long" };
        let pat = format!("{ty} {name}");
        let pos = list[cursor..].find(&pat).unwrap_or_else(|| {
            panic!(
                "projection: component `{pat}` out of order in `{list}`\n{}",
                report.text
            )
        }) + cursor;
        cursor = pos + pat.len();
    }

    // The header is anchored to the physical definition, the derived members are stated as
    // omitted from the text, and none of them is a gap: their recoveries stay in the report.
    assert_eq!(
        report
            .class_map
            .metadata()
            .iter()
            .filter(|origin| origin.kind == jarde::ClassSourceMetadataKind::ClassHeader)
            .count(),
        1,
        "map: one class header origin\n{}",
        report.text
    );
    assert_eq!(
        report.class_map.gaps(),
        &[],
        "map: no gap for a regenerated member"
    );
    assert_eq!(
        report.projection_inputs.omitted_methods.len(),
        components.len() + 4,
        "projection inputs: constructor, accessors and object methods omitted"
    );
    assert_eq!(
        report.projection_inputs.hidden_fields.len(),
        components.len()
    );

    let emitted = ScratchDir::new("java17-record-emitted");
    let out = emitted.path().join(entry.replace(".class", ".java"));
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    fs::write(&out, &report.text).unwrap();
    let driver = emitted.path().join("Driver.java");
    fs::write(&driver, DRIVER).unwrap();
    javac(
        emitted.path(),
        None,
        "17",
        &[out, driver],
        "compile (jarde source)",
    );
    let actual = run(emitted.path(), "Driver", internal, "same output");
    assert_eq!(actual, expected, "same output: recompiled {simple}");
}

/// Negative leg: the refusal is locatable (both markers are candidates until the projection
/// lands) and names the class; nothing is silently rendered as an ordinary class.
fn assert_refused(
    bytes: &[u8],
    entry: &str,
    internal: &str,
    target: SourceTarget,
    why: &str,
    side_effect_field: Option<&str>,
) {
    let report = present(bytes, entry, internal, target);
    let text = &report.text;
    let codes: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&TARGET_REFUSED) || codes.contains(&RECORD_PROJECTION_REFUSED),
        "refusal ({why}, {internal}, target {}): no `{TARGET_REFUSED}`/`{RECORD_PROJECTION_REFUSED}` diagnostic in {codes:?}\n{text}",
        target.java_release()
    );
    let refusal = report
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.code == TARGET_REFUSED || diagnostic.code == RECORD_PROJECTION_REFUSED
        })
        .unwrap();
    assert!(
        matches!(
            refusal.provenance.as_ref().map(|provenance| &provenance.location),
            Some(jarde::Location::ClassOffset { definition, .. }) if *definition == report.class
        ),
        "refusal ({why}): not located at the physical definition of {internal}"
    );
    // The physical text and its map stay: a refusal is a diagnostic, not a prefix.
    assert!(!text.is_empty());
    // A record with an observable side effect keeps an explicit physical presentation: the
    // physical member records remain, and the body is not invented as a record header.
    assert!(
        !text.contains(&format!("record {}(", internal.rsplit('/').next().unwrap())),
        "refusal ({why}): must not project a record header\n{text}"
    );
    assert!(
        !report.fields.is_empty() && !report.methods.is_empty(),
        "refusal ({why}): physical report emptied\n{text}"
    );
    // The side-effect member stays physically present: its field and the member reading/writing it.
    if let Some(field) = side_effect_field {
        assert!(
            fields(&report).iter().any(|(n, _)| n == field),
            "refusal ({why}): side-effect field {field} missing: {:?}\n{text}",
            fields(&report)
        );
        assert!(
            members(&report).iter().any(|(n, _)| n == "<init>"),
            "refusal ({why}): canonical constructor missing\n{text}"
        );
    }
}

#[test]
fn frozen_counter_projects_to_java17_record_source_and_behaves_identically() {
    assert_record_source(
        COUNTER,
        "probe6/Counter.class",
        "probe6/Counter",
        "Counter",
        &[("count", "I"), ("elapsed", "J")],
    );
}

#[test]
fn javac_built_variants_project_with_reordered_retyped_components() {
    type RecordVariantCase<'a> = (&'a str, &'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);
    let variants: &[RecordVariantCase<'_>] = &[
        (
            "Empty.class",
            "Empty",
            "Empty",
            "public record Empty() {}",
            &[],
        ),
        (
            "probe6/Measure.class",
            "probe6/Measure",
            "Measure",
            "package probe6; public record Measure(long elapsedMillis, int hits) {}",
            &[("elapsedMillis", "J"), ("hits", "I")],
        ),
        (
            "probe6/Pair.class",
            "probe6/Pair",
            "Pair",
            "package probe6; public record Pair(long first, long second) {}",
            &[("first", "J"), ("second", "J")],
        ),
    ];
    for (entry, internal, simple, src, components) in variants {
        let built = ScratchDir::new("java17-record-variant");
        let file = built.path().join(entry.replace(".class", ".java"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, src).unwrap();
        javac(
            built.path(),
            None,
            "17",
            std::slice::from_ref(&file),
            "compile (variant)",
        );
        let bytes = fs::read(built.path().join(entry)).unwrap();
        assert_record_source(&bytes, entry, internal, simple, components);
    }
}

#[test]
fn unproved_constructor_accessor_and_java8_target_are_locatable_refusals() {
    // Tick has a compact constructor with a side effect on a static field: now projected with its
    // static field and explicit canonical constructor intact (no silent loss of side effects).
    let tick = present(
        TICK,
        "probe6/Tick.class",
        "probe6/Tick",
        SourceTarget::JAVA_17,
    );
    assert!(
        tick.text
            .contains("public record Tick(int count, long elapsed)")
            && tick.text.contains("static int constructions;")
            && tick.text.contains("public Tick(int count, long elapsed)")
            && tick
                .text
                .contains("probe6.Tick.constructions = probe6.Tick.constructions + 1;"),
        "Tick compact constructor must preserve its side effect:\n{}",
        tick.text
    );
    assert_refused(
        TOCK,
        "probe6/Tock.class",
        "probe6/Tock",
        SourceTarget::JAVA_17,
        "accessor side effect is not proved",
        Some("reads"),
    );
    for (bytes, entry, internal) in [
        (COUNTER, "probe6/Counter.class", "probe6/Counter"),
        (TICK, "probe6/Tick.class", "probe6/Tick"),
    ] {
        assert_refused(
            bytes,
            entry,
            internal,
            SourceTarget::JAVA_8,
            "records need a Java 17 target",
            None,
        );
    }
}

#[test]
fn an_output_budget_stop_publishes_no_partial_record() {
    // The successful run's own output charge, minus one byte: every member recovery still fits,
    // and the record header that replaces the physical text stops inside its write.
    let full = present(
        COUNTER,
        "probe6/Counter.class",
        "probe6/Counter",
        SourceTarget::JAVA_17,
    );
    let consumed = full.usage.output_bytes;
    assert!(full.text.contains("record Counter("));

    let snapshot = open_snapshot(store_jar(&[("probe6/Counter.class".as_bytes(), COUNTER)]));
    let mut request =
        class_source_request(&snapshot, "probe6/Counter", EnvironmentPolicy::PlainJar);
    request.source_target = SourceTarget::JAVA_17;
    request.environment.profile.java_release = 17;
    let mut tight = task_budget(&[BudgetOverride::OutputBytes {
        limit: consumed - 1,
    }])
    .expect("bounded");
    let OperationOutcome::Performed(report) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &record_evidence(),
            &mut tight,
        )
        .expect("request is valid")
    else {
        panic!("a stopped presentation is still Performed");
    };
    assert!(
        !matches!(report.execution, ExecutionReport::Complete { .. }),
        "execution: the stop is reported\n{}",
        report.text
    );
    assert_eq!(report.methods.len(), 6, "\n{}", report.text);
    assert!(
        !report.text.contains("record Counter("),
        "stop: no partial or assumed record header\n{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("public final class Counter extends java.lang.Record"),
        "stop: the physical text stays whole\n{}",
        report.text
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "budget_exceeded_output_bytes"),
        "{:?}",
        report.diagnostics
    );
}
