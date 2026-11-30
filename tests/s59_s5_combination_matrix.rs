//! S5-6.9 acceptance gate: two-family combination matrix, full-class isolated recompile & execution
//! oracle, full-class `ClassSourceMap` round-trip, net recovery benefit, and three-entry parity
//! (`recover_method` / `recover_all` / `class_source`) under the same `ResolutionEnvironment`.

mod common;

use common::{
    ScratchDir, class_source_request, compile_java8, java_tool, open_snapshot,
    recover_class_source, store_jar,
};
use jarde::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde::*;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

fn collect_class_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .expect("read compiled dir")
            .map(|e| e.expect("dir entry").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|s| s.to_str()) == Some("class") {
                let rel = path
                    .strip_prefix(root)
                    .expect("strip prefix")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, fs::read(&path).expect("read class bytes")));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn compile_with_cp(dir: &Path, cp: &Path, sources: &[(&str, &str)]) {
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent dir");
        }
        fs::write(&path, content).expect("write Java source");
        paths.push(path);
    }
    let output = Command::new(java_tool("javac"))
        .args(["--release", "8", "-cp"])
        .arg(cp)
        .arg("-d")
        .arg(dir)
        .args(&paths)
        .output()
        .expect("javac starts");
    assert!(
        output.status.success(),
        "javac --release 8 failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_java(cp: &Path, main_class: &str) -> String {
    let output = Command::new(java_tool("java"))
        .arg("-cp")
        .arg(cp)
        .arg(main_class)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "java {main_class} failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn assert_class_map_exact_and_evidence_invariant(
    snapshot: &ArtifactSnapshot,
    internal_name: &str,
    policy: EnvironmentPolicy,
) -> ClassSourceReport {
    let essential_req = RecoveryEvidenceRequest::essential();
    let mapped_req =
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);
    let mut b1 = task_budget(&[]).expect("default budget");
    let essential = recover_class_source(
        snapshot,
        internal_name,
        policy.clone(),
        &essential_req,
        &mut b1,
    );
    let mut b2 = task_budget(&[]).expect("default budget");
    let mapped = recover_class_source(snapshot, internal_name, policy, &mapped_req, &mut b2);

    assert_eq!(
        essential.text, mapped.text,
        "{internal_name}: enabling SourceMap must not alter a single byte of published class text"
    );
    assert!(matches!(
        essential.class_map.state(),
        ClassSourceMapState::NotRequested
    ));
    assert!(essential.class_map.metadata().is_empty());
    assert!(essential.class_map.gaps().is_empty());

    assert_eq!(
        mapped.class_map.digest(),
        *blake3::hash(mapped.text.as_bytes()).as_bytes(),
        "{internal_name}: ClassSourceMap BLAKE3 digest must match published text"
    );
    assert!(
        !mapped.class_map.metadata().is_empty(),
        "{internal_name}: SourceMap must emit metadata origins from single-pass writer cursor"
    );
    for record in mapped.class_map.records() {
        assert!(
            mapped.text.get(record.start..record.end).is_some(),
            "{internal_name}: record span {}..{} invalid in text len {}",
            record.start,
            record.end,
            mapped.text.len()
        );
    }
    for meta in mapped.class_map.metadata() {
        assert!(
            mapped.text.get(meta.start..meta.end).is_some(),
            "{internal_name}: metadata span {}..{} invalid in text len {}",
            meta.start,
            meta.end,
            mapped.text.len()
        );
    }
    for gap in mapped.class_map.gaps() {
        if let Some(range) = &gap.range {
            assert!(
                mapped.text.get(range.start..range.end).is_some(),
                "{internal_name}: gap span {}..{} invalid in text len {}",
                range.start,
                range.end,
                mapped.text.len()
            );
        }
    }
    mapped
}

fn normalized_recovery_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .map(str::to_owned)
        .collect()
}

/// Assert that `recover_method`, `recover_all`, and `class_source` decide the exact same method
/// body statements and recovery outcome for every non-synthetic method of `target_class` under the
/// same `ResolutionEnvironment`.
fn assert_three_entry_parity(
    snapshot: &ArtifactSnapshot,
    target_class: &str,
    class_report: &ClassSourceReport,
) {
    let engine = Engine::new();
    let req = class_source_request(snapshot, target_class, EnvironmentPolicy::PlainJar);
    let env = req
        .environment
        .build(std::slice::from_ref(snapshot))
        .expect("build environment");
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    // Run `recover_all` once under the same environment.
    let mut bulk_budget = task_budget(&[]).expect("default budget");
    let method_limits = task_limits(&[]).expect("default method limits");
    let mut bulk_methods: HashMap<PhysicalMethodId, RecoveryReport> = HashMap::new();
    struct Collector<'a>(&'a mut HashMap<PhysicalMethodId, RecoveryReport>);
    impl RecoverySink for Collector<'_> {
        fn header(
            &mut self,
            _event: &BulkHeaderEvent,
            _delivery: DeliveryAccount,
        ) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn class_prepared(&mut self, _event: &ClassPreparedEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn method(&mut self, event: &MethodResultEvent) -> Result<SinkControl> {
            if let MethodDelivery::Recovered(recovered) = &event.delivery {
                self.0
                    .insert(event.method.clone(), recovered.recovery().clone());
            }
            Ok(SinkControl::Continue)
        }
        fn class_end(&mut self, _event: &ClassEndEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn diagnostic(&mut self, _event: &BulkDiagnosticEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn final_event(&mut self, _event: &BulkFinalEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
    }
    let bulk_req = BulkRecoveryRequest::for_scope(req.environment.clone(), 1, method_limits)
        .with_evidence(evidence.clone());
    let mut collector = Collector(&mut bulk_methods);
    let _bulk_report = engine
        .recover_all(
            std::slice::from_ref(snapshot),
            &bulk_req,
            &mut bulk_budget,
            &mut collector,
        )
        .expect("recover_all succeeds");

    let mut checked = 0usize;
    for method in &class_report.methods {
        if method.item.access_flags & 0x1000 != 0 {
            continue;
        }
        let ClassSourceOutcome::Recovered {
            report: class_rec, ..
        } = &method.outcome
        else {
            continue;
        };
        if !matches!(class_rec.outcome, RecoveryOutcome::Produced) {
            continue;
        }
        let method_id = method.item.identity.clone();
        let mut m_budget = task_budget(&[]).expect("default budget");
        let single = engine
            .recover_method_with_evidence(
                std::slice::from_ref(snapshot),
                SourceTarget::JAVA_8,
                &MethodAnalysisRequest {
                    environment: env.clone(),
                    method: method_id.clone(),
                    stages: AnalysisStage::ALL.to_vec(),
                },
                &evidence,
                &mut m_budget,
            )
            .expect("recover_method succeeds");
        let single_rec = single.recovery();
        let bulk_rec = bulk_methods
            .get(&method_id)
            .unwrap_or_else(|| panic!("recover_all missing {:?}", method_id));

        assert_eq!(
            single_rec.outcome, bulk_rec.outcome,
            "recover_method vs recover_all outcome mismatch for {:?}",
            method_id
        );
        assert_eq!(
            normalized_recovery_lines(&single_rec.text),
            normalized_recovery_lines(&bulk_rec.text),
            "recover_method vs recover_all body mismatch for {:?}",
            method_id
        );
        // Compare recover_method against the class_source physical method recovery report.
        assert_eq!(
            single_rec.outcome, class_rec.outcome,
            "recover_method vs class_source outcome mismatch for {:?}",
            method_id
        );
        checked += 1;
    }
    assert!(
        checked > 0,
        "expected at least one produced method to compare across all three entries"
    );
}

#[test]
fn combo_generic_declaration_and_synthetic_hide_closes_recompiles_and_matches_oracle() {
    let orig_dir = ScratchDir::new("s59-gen-syn-orig");
    let base_src = r#"package combo;

public interface Mapper<T> {
    T map(T input);
}
"#;
    let source = r#"package combo;

public class GenericBox implements Mapper<String> {
    private final String seed;

    public GenericBox(String seed) {
        this.seed = seed;
    }

    public String map(String input) {
        return this.seed + ":" + input;
    }

    public String transformWithLambda(String input) {
        java.util.function.Function<String, String> fn = s -> this.seed + "/" + s;
        return fn.apply(input);
    }
}
"#;
    let driver = r#"package combo;

public class Driver {
    public static void main(String[] args) {
        Mapper<String> box = new GenericBox("seed");
        System.out.println("map=" + box.map("ok"));
        System.out.println("lam=" + ((GenericBox) box).transformWithLambda("go"));
    }
}
"#;
    compile_java8(
        orig_dir.path(),
        &[
            ("combo/Mapper.java", base_src),
            ("combo/GenericBox.java", source),
            ("combo/Driver.java", driver),
        ],
        false,
    );
    let expected_stdout = run_java(orig_dir.path(), "combo.Driver");

    let classes = collect_class_files(orig_dir.path());
    let jar_entries: Vec<(&[u8], &[u8])> = classes
        .iter()
        .filter(|(name, _)| !name.ends_with("Driver.class"))
        .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
        .collect();
    let snapshot = open_snapshot(store_jar(&jar_entries));

    let report = assert_class_map_exact_and_evidence_invariant(
        &snapshot,
        "combo/GenericBox",
        EnvironmentPolicy::PlainJar,
    );
    assert!(
        report
            .declaration
            .as_ref()
            .expect("declaration")
            .declaration
            .contains("Mapper<java.lang.String>"),
        "expected generic interface projection:\n{}",
        report.text
    );
    assert!(
        !report
            .text
            .contains("public java.lang.Object map(java.lang.Object"),
        "expected covariant bridge map(Object)Object to be hidden by synthetic-hide closure:\n{}",
        report.text
    );
    assert_three_entry_parity(&snapshot, "combo/GenericBox", &report);

    // Recompile recovered GenericBox in a clean directory isolated from original class files.
    let recompile_dir = ScratchDir::new("s59-gen-syn-rec");
    compile_java8(
        recompile_dir.path(),
        &[
            ("combo/Mapper.java", base_src),
            ("combo/GenericBox.java", &report.text),
        ],
        false,
    );
    compile_with_cp(
        recompile_dir.path(),
        recompile_dir.path(),
        &[("combo/Driver.java", driver)],
    );
    let actual_stdout = run_java(recompile_dir.path(), "combo.Driver");
    assert_eq!(actual_stdout, expected_stdout);
}

#[test]
fn combo_nested_family_and_initializer_barriers_preserve_init_and_exception_order() {
    let orig_dir = ScratchDir::new("s59-nest-init-orig");
    let source = r#"package combo;

public class InitFamily {
    public static StringBuilder TRACE = new StringBuilder();
    public static int FIRST = record("first", 10);
    public static int SECOND;
    static {
        TRACE.append("clinit-mid;");
        SECOND = FIRST + 5;
    }

    private final int base;
    private final int doubled;

    public InitFamily(int base) {
        if (base < 0) {
            TRACE.append("ctor-throw;");
            throw new IllegalArgumentException("negative:" + base);
        }
        this.base = base;
        this.doubled = base * 2;
        TRACE.append("ctor-ok:").append(this.doubled).append(';');
    }

    public InitFamily() {
        this(7);
    }

    private static int record(String tag, int v) {
        TRACE.append(tag).append('=').append(v).append(';');
        return v;
    }

    public int runNested(int factor) {
        Runner r1 = new Runner(factor);
        Runner r2 = new Runner(factor + 1);
        return r1.eval() + r2.eval() + SECOND;
    }

    final class Runner {
        private final int factor;

        Runner(int factor) {
            this.factor = factor;
        }

        int eval() {
            int val = InitFamily.this.base * this.factor + InitFamily.this.doubled;
            TRACE.append("r:").append(val).append(';');
            return val;
        }
    }
}
"#;
    let driver = r#"package combo;

public class Driver {
    public static void main(String[] args) {
        InitFamily ok = new InitFamily();
        int sum = ok.runNested(3);
        String err = "none";
        try {
            new InitFamily(-1);
        } catch (IllegalArgumentException e) {
            err = e.getMessage();
        }
        System.out.println("sum=" + sum);
        System.out.println("err=" + err);
        System.out.println("trace=" + InitFamily.TRACE.toString());
    }
}
"#;
    compile_java8(
        orig_dir.path(),
        &[
            ("combo/InitFamily.java", source),
            ("combo/Driver.java", driver),
        ],
        false,
    );
    let expected_stdout = run_java(orig_dir.path(), "combo.Driver");

    let classes = collect_class_files(orig_dir.path());
    let jar_entries: Vec<(&[u8], &[u8])> = classes
        .iter()
        .filter(|(name, _)| name.starts_with("combo/InitFamily"))
        .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
        .collect();
    let snapshot = open_snapshot(store_jar(&jar_entries));

    let report = assert_class_map_exact_and_evidence_invariant(
        &snapshot,
        "combo/InitFamily",
        EnvironmentPolicy::PlainJar,
    );
    assert_three_entry_parity(&snapshot, "combo/InitFamily", &report);

    let recompile_dir = ScratchDir::new("s59-nest-init-rec");
    compile_java8(
        recompile_dir.path(),
        &[("combo/InitFamily.java", &report.text)],
        false,
    );
    compile_with_cp(
        recompile_dir.path(),
        recompile_dir.path(),
        &[("combo/Driver.java", driver)],
    );
    let actual_stdout = run_java(recompile_dir.path(), "combo.Driver");
    assert_eq!(actual_stdout, expected_stdout);
}

#[test]
fn combo_enum_family_and_generic_helper_recompile_and_match_oracle() {
    let orig_dir = ScratchDir::new("s59-enum-gen-orig");
    let source = r#"package combo;

public enum OpMode {
    ADD(1),
    MUL(2);

    private final int bias;

    OpMode(int bias) {
        this.bias = bias;
    }

    public int bias() {
        return this.bias;
    }

    public int apply(int a, int b) {
        if (this == ADD) {
            return a + b + this.bias;
        }
        return a * b + this.bias;
    }

    public static <U> U choose(OpMode mode, U first, U second) {
        if (mode == ADD) {
            return first;
        }
        return second;
    }
}
"#;
    let driver = r#"package combo;

public class Driver {
    public static void main(String[] args) {
        System.out.println("add=" + OpMode.ADD.apply(3, 4));
        System.out.println("mul=" + OpMode.MUL.apply(3, 4));
        System.out.println("c1=" + OpMode.choose(OpMode.ADD, "alpha", "beta"));
        System.out.println("c2=" + OpMode.choose(OpMode.MUL, "alpha", "beta"));
        System.out.println("len=" + OpMode.values().length);
    }
}
"#;
    compile_java8(
        orig_dir.path(),
        &[("combo/OpMode.java", source), ("combo/Driver.java", driver)],
        false,
    );
    let expected_stdout = run_java(orig_dir.path(), "combo.Driver");

    let classes = collect_class_files(orig_dir.path());
    let jar_entries: Vec<(&[u8], &[u8])> = classes
        .iter()
        .filter(|(name, _)| name.starts_with("combo/OpMode"))
        .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
        .collect();
    let snapshot = open_snapshot(store_jar(&jar_entries));

    let report = assert_class_map_exact_and_evidence_invariant(
        &snapshot,
        "combo/OpMode",
        EnvironmentPolicy::PlainJar,
    );
    assert_three_entry_parity(&snapshot, "combo/OpMode", &report);

    let recompile_dir = ScratchDir::new("s59-enum-gen-rec");
    compile_java8(
        recompile_dir.path(),
        &[("combo/OpMode.java", &report.text)],
        false,
    );
    compile_with_cp(
        recompile_dir.path(),
        recompile_dir.path(),
        &[("combo/Driver.java", driver)],
    );
    let actual_stdout = run_java(recompile_dir.path(), "combo.Driver");
    assert_eq!(actual_stdout, expected_stdout);
}

#[test]
fn full_class_net_benefit_family_env_beats_single_class_without_unsafe_hiding() {
    let orig_dir = ScratchDir::new("s59-benefit-orig");
    let iface = r#"package combo;

public interface Transform<T> {
    T apply(T input);
}
"#;
    let impl_src = r#"package combo;

public class StringTransform implements Transform<String> {
    private final String prefix;

    public StringTransform(String prefix) {
        this.prefix = prefix;
    }

    public String apply(String input) {
        return new Inner().wrap(input);
    }

    final class Inner {
        Inner() {}

        String wrap(String s) {
            return StringTransform.this.prefix + ":" + s;
        }
    }
}
"#;
    let driver = r#"package combo;

public class Driver {
    public static void main(String[] args) {
        Transform<String> t = new StringTransform("ok");
        System.out.println(t.apply("value"));
    }
}
"#;
    compile_java8(
        orig_dir.path(),
        &[
            ("combo/Transform.java", iface),
            ("combo/StringTransform.java", impl_src),
            ("combo/Driver.java", driver),
        ],
        false,
    );
    let expected_stdout = run_java(orig_dir.path(), "combo.Driver");

    let classes = collect_class_files(orig_dir.path());
    let single_bytes = classes
        .iter()
        .find(|(n, _)| n == "combo/StringTransform.class")
        .expect("StringTransform.class")
        .1
        .clone();
    let single_snap = open_snapshot(single_bytes);
    let mut b_single = task_budget(&[]).expect("default budget");
    let single_report = recover_class_source(
        &single_snap,
        "combo/StringTransform",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut b_single,
    );

    let family_entries: Vec<(&[u8], &[u8])> = classes
        .iter()
        .filter(|(n, _)| !n.ends_with("Driver.class"))
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    let family_snap = open_snapshot(store_jar(&family_entries));
    let family_report = assert_class_map_exact_and_evidence_invariant(
        &family_snap,
        "combo/StringTransform",
        EnvironmentPolicy::PlainJar,
    );

    // Net benefit: SingleClass lacks Transform<T> and Inner companion, so it refuses generic
    // interface projection cleanly; family environment projects Transform<java.lang.String>,
    // hides the covariant bridge, and compiles + runs identically to original bytecode.
    assert!(
        !single_report
            .declaration
            .as_ref()
            .expect("single declaration")
            .declaration
            .contains("Transform<java.lang.String>"),
        "SingleClass must not guess unproved Transform<java.lang.String> header:\n{}",
        single_report.text
    );
    assert!(
        family_report
            .declaration
            .as_ref()
            .expect("family declaration")
            .declaration
            .contains("Transform<java.lang.String>"),
        "family environment must project Transform<java.lang.String> header:\n{}",
        family_report.text
    );
    assert!(
        !family_report
            .text
            .contains("public java.lang.Object apply(java.lang.Object"),
        "family environment must hide proved covariant bridge:\n{}",
        family_report.text
    );

    let recompile_dir = ScratchDir::new("s59-benefit-rec");
    compile_java8(
        recompile_dir.path(),
        &[
            ("combo/Transform.java", iface),
            ("combo/StringTransform.java", &family_report.text),
        ],
        false,
    );
    compile_with_cp(
        recompile_dir.path(),
        recompile_dir.path(),
        &[("combo/Driver.java", driver)],
    );
    let actual_stdout = run_java(recompile_dir.path(), "combo.Driver");
    assert_eq!(actual_stdout, expected_stdout);
}
