use super::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::{
    fs,
    io::{Cursor, Write},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

const OP: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/enum-constant-specific-body/Op.java"
);
const MIXED: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/enum-constant-specific-body/Mixed.java"
);
const PLAIN: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/enum-constant-specific-body/Plain.java"
);
const STAGE: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/enum-declaration/Stage.java"
);
const MEASURE: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/enum-declaration/user-static-boundary/Measure.java"
);
const DOUBLE_OPERATIONS: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt12-anonymous-enum-audit/TestEnums2a/DoubleOperations.java"
);
const IOPS: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt12-anonymous-enum-audit/TestEnums2a/IOps.java"
);
const UNRELATED: &str =
    "package demo; public class Other { public static Object make() { return new Object() {}; } }";

fn budget() -> Budget {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.input_bytes = u64::MAX;
    limits.archive_entries = u64::MAX;
    limits.entry_bytes = u64::MAX;
    limits.read_bytes = u64::MAX;
    limits.class_bytes = u64::MAX;
    limits.attribute_bytes = u64::MAX;
    limits.code_bytes = u64::MAX;
    limits.class_headers = u64::MAX;
    limits.method_bodies = u64::MAX;
    limits.ir_items = u64::MAX;
    limits.ir_edges = u64::MAX;
    limits.analysis_steps = u64::MAX;
    limits.output_bytes = u64::MAX;
    Budget::new(limits)
}

fn compiled_entries(debug: bool) -> Vec<(Vec<u8>, Vec<u8>)> {
    compiled_entries_with_op(debug, OP)
}

fn compiled_double_operations(debug: bool) -> Vec<(Vec<u8>, Vec<u8>)> {
    compiled_double_operations_source(debug, DOUBLE_OPERATIONS)
}

fn compiled_double_operations_source(debug: bool, enum_source: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    compiled_enum_body_source(debug, "DoubleOperations", enum_source)
}

/// One enum-with-constant-bodies source beside its `IOps` interface, compiled to the same
/// `demo/` entry layout the DT-12 harness reads. The file stem must name the public class.
fn compiled_enum_body_source(
    debug: bool,
    class_name: &str,
    enum_source: &str,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-dt12-enum-body-{}-{nonce}-{}",
        std::process::id(),
        NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(dir.join("source/demo")).unwrap();
    let classes = dir.join("classes");
    fs::create_dir_all(&classes).unwrap();
    fs::write(
        dir.join("source/demo").join(format!("{class_name}.java")),
        enum_source,
    )
    .unwrap();
    fs::write(dir.join("source/demo/IOps.java"), IOPS).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8"])
        .arg(if debug { "-g" } else { "-g:none" })
        .arg("-d")
        .arg(&classes)
        .arg(dir.join("source/demo").join(format!("{class_name}.java")))
        .arg(dir.join("source/demo/IOps.java"))
        .output()
        .expect("javac is available for the frozen DT-12 source");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let mut entries = Vec::new();
    for entry in fs::read_dir(classes.join("demo")).unwrap() {
        let path = entry.unwrap().path();
        entries.push((
            format!("demo/{}", path.file_name().unwrap().to_string_lossy()).into_bytes(),
            fs::read(path).unwrap(),
        ));
    }
    fs::remove_dir_all(dir).unwrap();
    entries
}

fn compiled_entries_with_op(debug: bool, op_source: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-enum-body-{}-{nonce}-{}",
        std::process::id(),
        NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(dir.join("source")).unwrap();
    fs::create_dir_all(dir.join("classes")).unwrap();
    for (name, source) in [
        ("Op.java", op_source),
        ("Mixed.java", MIXED),
        ("Plain.java", PLAIN),
        ("Other.java", UNRELATED),
        ("Stage.java", STAGE),
        ("Measure.java", MEASURE),
    ] {
        fs::write(dir.join("source").join(name), source).unwrap();
    }
    let compile = Command::new("javac")
        .args(["--release", "8"])
        .arg(if debug { "-g" } else { "-g:none" })
        .arg("-d")
        .arg(dir.join("classes"))
        .args(["-sourcepath"])
        .arg(dir.join("source"))
        .args(["-d"])
        .arg(dir.join("classes"))
        .arg(dir.join("source/Op.java"))
        .arg(dir.join("source/Mixed.java"))
        .arg(dir.join("source/Plain.java"))
        .arg(dir.join("source/Other.java"))
        .arg(dir.join("source/Stage.java"))
        .arg(dir.join("source/Measure.java"))
        .output()
        .expect("javac is available for the frozen enum evidence");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir.join("classes/demo")).unwrap() {
        let path = entry.unwrap().path();
        entries.push((
            format!("demo/{}", path.file_name().unwrap().to_string_lossy()).into_bytes(),
            fs::read(path).unwrap(),
        ));
    }
    for name in ["Stage.class", "Measure.class"] {
        entries.push((
            name.as_bytes().to_vec(),
            fs::read(dir.join("classes").join(name)).unwrap(),
        ));
    }
    fs::remove_dir_all(dir).unwrap();
    entries
}

fn jar(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    let mut zip = ZipArchiveWriter::new(&mut output);
    for (name, bytes) in entries {
        let (mut entry, config) = zip
            .new_file(EntryPath::verbatim(name.clone()))
            .compression_method(CompressionMethod::new(0))
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, descriptor) = writer.finish().unwrap();
        entry.finish(descriptor).unwrap();
    }
    zip.finish().unwrap();
    output.into_inner()
}

/// A root report beside the enum proof facts its report no longer carries. Field access
/// resolves here first, so `report.enum_constant_proof` reads the observed state and every
/// other field reads through to the report.
#[derive(Debug)]
struct ObservedClassSource {
    report: ClassSourceReport,
    relations: Vec<PendingEnumConstantBodyRelation>,
    enum_constant_proof: crate::class_source::ClassSourceEnumConstantProof,
    enum_constructor_signatures: jarde_java::class_unit::EnumConstructorSignatures,
}

impl std::ops::Deref for ObservedClassSource {
    type Target = ClassSourceReport;

    fn deref(&self) -> &ClassSourceReport {
        &self.report
    }
}

fn report_with_budget(
    entries: &[(Vec<u8>, Vec<u8>)],
    class: &str,
    mut budget: Budget,
) -> ObservedClassSource {
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar(entries)), &mut budget)
        .unwrap();
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: jarde_reader::view::LoaderId("app".to_owned()),
    };
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment,
    };
    let (report, relations, enum_constant_proof, enum_constructor_signatures) =
        enum_body_relation_observation::observe_with_enum_constructor_signatures(
            &request,
            |request| match engine
                .class_source(std::slice::from_ref(&snapshot), request, &mut budget)
                .unwrap()
            {
                OperationOutcome::Performed(report) => report,
                other => {
                    panic!("class source did not select one enum definition: {other:?}")
                }
            },
        );
    ObservedClassSource {
        report,
        relations,
        enum_constant_proof,
        enum_constructor_signatures,
    }
}

fn report(entries: &[(Vec<u8>, Vec<u8>)], class: &str) -> ObservedClassSource {
    report_with_budget(entries, class, budget())
}

fn nested_enum_entries() -> Vec<(Vec<u8>, Vec<u8>)> {
    nested_enum_entries_named("NestedShape", "Major", "Minor")
}

fn nested_enum_entries_named(owner: &str, major: &str, minor: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-nested-enum-{}-{nonce}-{}",
        std::process::id(),
        NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let source = dir.join(format!("source/dt13/{owner}.java"));
    let classes = dir.join("classes");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::create_dir_all(&classes).unwrap();
    fs::write(
        &source,
        "package dt13; public class NestedShape { public enum Major { FIRST, SECOND; public enum Minor { LEFT, RIGHT } } public static String observe() { return Major.FIRST + \" : \" + Major.Minor.LEFT; } public static String literal() { return \"dt13.NestedShape$Major\"; } }".replace("NestedShape", owner).replace("Major", major).replace("Minor", minor),
    )
    .unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&classes)
        .arg(&source)
        .output()
        .expect("javac is available for nested enum proof tests");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let entries = fs::read_dir(classes.join("dt13"))
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (
                format!("dt13/{}", path.file_name().unwrap().to_string_lossy()).into_bytes(),
                fs::read(path).unwrap(),
            )
        })
        .collect();
    fs::remove_dir_all(dir).unwrap();
    entries
}

fn compiled_default_package_entries(file_name: &str, source: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-nested-body-fix-{}-{nonce}-{}",
        std::process::id(),
        NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let source_path = dir.join("source").join(file_name);
    let classes = dir.join("classes");
    fs::create_dir_all(source_path.parent().unwrap()).unwrap();
    fs::create_dir_all(&classes).unwrap();
    fs::write(&source_path, source).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&classes)
        .arg(&source_path)
        .output()
        .expect("javac is available for the frozen nested-body sources");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let mut entries: Vec<(Vec<u8>, Vec<u8>)> = fs::read_dir(&classes)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
                    .into_bytes(),
                fs::read(path).unwrap(),
            )
        })
        .collect();
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    fs::remove_dir_all(dir).unwrap();
    entries
}

fn compiled_p_entries(sources: &[(&str, &str)]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-nested-body-fix-p-{}-{nonce}-{}",
        std::process::id(),
        NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let classes = dir.join("classes");
    fs::create_dir_all(&classes).unwrap();
    let mut arguments = Vec::new();
    for (name, source) in sources {
        let path = dir.join("source").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, source).unwrap();
        arguments.push(path);
    }
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&classes)
        .args(&arguments)
        .output()
        .expect("javac is available for the frozen nested-body sources");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let mut entries: Vec<(Vec<u8>, Vec<u8>)> = fs::read_dir(classes.join("p"))
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (
                format!("p/{}", path.file_name().unwrap().to_string_lossy()).into_bytes(),
                fs::read(path).unwrap(),
            )
        })
        .collect();
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    fs::remove_dir_all(dir).unwrap();
    entries
}

fn report_from_jar_bytes(jar_bytes: Vec<u8>, class: &str) -> ObservedClassSource {
    let engine = Engine::new();
    let mut budget = budget();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar_bytes), &mut budget)
        .unwrap();
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: jarde_reader::view::LoaderId("app".to_owned()),
    };
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment,
    };
    let (report, relations, enum_constant_proof, enum_constructor_signatures) =
        enum_body_relation_observation::observe_with_enum_constructor_signatures(
            &request,
            |request| match engine
                .class_source(std::slice::from_ref(&snapshot), request, &mut budget)
                .unwrap()
            {
                OperationOutcome::Performed(report) => report,
                other => panic!("class source did not select one definition: {other:?}"),
            },
        );
    ObservedClassSource {
        report,
        relations,
        enum_constant_proof,
        enum_constructor_signatures,
    }
}

const NESTED_IFACE_ENUM: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-01/inner-enum-args-patrol/fixture/N2.java"
);
const USER_DOLLAR_ENUM: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-01/inner-enum-args-patrol/nested-bodies-matrix/fix/Weird$Name.java"
);
const TWO_LEVEL_ENUM: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-01/inner-enum-args-patrol/nested-bodies-matrix/fix/TwoLevel.java"
);
const DUAL_SHAPE_ENUM: &str = include_str!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-01/inner-enum-args-patrol/nested-bodies-matrix/fix/Holder3.java"
);

/// The mixed shape the patrol froze as `fam.jar`: two int-argument constant bodies plus one
/// ordinary int-argument constant, all on one shared `(Ljava/lang/String;II)V` constructor.
const MIXED_COMBO_ENUM: &str = r#"package p;

public enum Combo {
    ADD(1) {
        @Override
        public int apply(int a, int b) {
            return a + b;
        }
    },
    MUL(2) {
        @Override
        public int apply(int a, int b) {
            return a * b;
        }
    },
    ID(0);

    private final int code;

    Combo(int code) {
        this.code = code;
    }

    public int apply(int a, int b) {
        return code;
    }

    public static void main(String[] args) {
        System.out.println(ADD.apply(3, 4));
        System.out.println(MUL.apply(3, 4));
        System.out.println(ID.apply(3, 4));
    }
}
"#;

/// Three user parameters per body constant: int, String, and a narrowed `(byte)` literal.
const MIXED_TRIO_ENUM: &str = r#"package p;

public enum Trio {
    ONE(1, "one", (byte) 4) {
        @Override
        public String describe(int extra) {
            return "ONE:" + extra;
        }
    },
    TWO(2, "two", (byte) 5) {
        @Override
        public String describe(int extra) {
            return "TWO:" + extra;
        }
    };

    private final int code;
    private final String label;
    private final byte small;

    Trio(int code, String label, byte small) {
        this.code = code;
        this.label = label;
        this.small = small;
    }

    public abstract String describe(int extra);

    public static void main(String[] args) {
        System.out.println(ONE.describe(10));
        System.out.println(TWO.describe(20));
    }
}
"#;

/// One static-field-reference argument per body constant. The constant-body obligations
/// parameterize for it, but the initializer-sidecar witness still refuses: the initializer
/// recovery cannot yet model a `getstatic` construction argument, so the group stays
/// field-by-field. This boundary is registered, not silently widened.
const MIXED_STATIC_FIELD_ENUM: &str = r#"package p;

public enum Gs {
    ONE(Simple.A) {
        @Override
        public int id() {
            return 11;
        }
    },
    TWO(Simple.B) {
        @Override
        public int id() {
            return 22;
        }
    };

    private final Simple s;

    Gs(Simple s) {
        this.s = s;
    }

    public abstract int id();

    public Simple owner() {
        return s;
    }
}
"#;

/// The nested mixed shape the patrol registered: a nested enum whose constants mix
/// int-argument bodies with one ordinary int-argument constant.
const NESTED_MIXED_ENUM: &str = r#"package p;

public class Holder {
    public enum Op {
        PLUS(1) {
            @Override
            public int apply(int a, int b) {
                return a + b;
            }
        },
        MUL(2) {
            @Override
            public int apply(int a, int b) {
                return a * b;
            }
        },
        ID(0);

        private final int k;

        Op(int k) {
            this.k = k;
        }

        public int apply(int a, int b) {
            return k;
        }
    }
}
"#;

#[test]
fn nested_enum_constant_bodies_fold_with_the_same_structural_obligations() {
    let entries = compiled_default_package_entries("N2.java", NESTED_IFACE_ENUM);
    let report = report(&entries, "N2$Operation");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &report.enum_constant_proof
    else {
        panic!(
            "the nested interface enum must fold: {:?}",
            report.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 2);
    assert_eq!(report.relations.len(), 2);
    for relation in &report.relations {
        let proof = relation.body_proof.as_ref().expect("body proof runs");
        let methods = proof.as_ref().expect("the child body proves");
        assert!(!methods.is_empty());
        assert!(relation.use_census.exclusive);
    }
    assert!(
        report.text.contains("PLUS {"),
        "folded text: {}",
        report.text
    );
    assert!(
        report.text.contains("return arg1 + arg2;"),
        "{}",
        report.text
    );
    assert!(report.text.contains("MINUS {"));
    assert!(report.text.contains("return arg1 - arg2;"));
    assert!(
        !report
            .text
            .contains("public static final N2$Operation PLUS;"),
        "the physical constant field is not presented twice: {}",
        report.text
    );
}

#[test]
fn mixed_argument_constant_bodies_fold_as_one_ordered_group() {
    let entries = compiled_p_entries(&[("Combo.java", MIXED_COMBO_ENUM)]);
    let report = report(&entries, "p/Combo");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &report.enum_constant_proof
    else {
        panic!(
            "the mixed three-constant group must fold: {:?}",
            report.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 3);
    assert_eq!(report.relations.len(), 2);
    assert_eq!(group.constants[2].subclass, None);
    // The argument spellings are the arbitrary-argument channel's own narrowings.
    assert!(report.text.contains("ADD(1) {"), "{}", report.text);
    assert!(report.text.contains("MUL(2) {"));
    assert!(report.text.contains("    ID(0);"));
    // The shared constructor spells its user tail through the one shared spelling.
    assert!(
        report
            .text
            .contains("private Combo(int arg0) {\n        this.code = arg0;\n    }"),
        "{}",
        report.text
    );
    assert!(
        !report.text.contains("public static final p.Combo ADD;"),
        "the folded constant is not presented twice: {}",
        report.text
    );
    assert!(report.text.contains("return arg1 + arg2;"));
    assert!(report.text.contains("return arg1 * arg2;"));
    assert!(report.text.contains("return this.code;"));
}

#[test]
fn three_argument_constant_bodies_fold_with_narrowed_literals() {
    let entries = compiled_p_entries(&[("Trio.java", MIXED_TRIO_ENUM)]);
    let report = report(&entries, "p/Trio");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &report.enum_constant_proof
    else {
        panic!(
            "the three-argument body group must fold: {:?}",
            report.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 2);
    assert!(
        report.text.contains("ONE(1, \"one\", (byte) 4) {"),
        "{}",
        report.text
    );
    assert!(report.text.contains("TWO(2, \"two\", (byte) 5) {"));
    assert!(
        report
            .text
            .contains("private Trio(int arg0, java.lang.String arg1, byte arg2) {"),
        "{}",
        report.text
    );
}

#[test]
fn nested_mixed_constant_bodies_fold_with_the_same_obligations() {
    let entries = compiled_p_entries(&[("Holder.java", NESTED_MIXED_ENUM)]);
    let report = report(&entries, "p/Holder$Op");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &report.enum_constant_proof
    else {
        panic!(
            "the nested mixed group must fold: {:?}",
            report.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 3);
    assert!(report.text.contains("PLUS(1) {"), "{}", report.text);
    assert!(report.text.contains("MUL(2) {"));
    assert!(report.text.contains("    ID(0);"));
}

#[test]
fn static_field_argument_constant_bodies_stay_field_by_field() {
    let entries = compiled_p_entries(&[
        (
            "Simple.java",
            "package p;\n\npublic enum Simple {\n    A,\n    B\n}\n",
        ),
        ("Gs.java", MIXED_STATIC_FIELD_ENUM),
    ]);
    let report = report(&entries, "p/Gs");
    assert!(
        matches!(
            &report.enum_constant_proof,
            crate::class_source::ClassSourceEnumConstantProof::Refused { reason }
                if reason.contains("initializer")
        ),
        "the getstatic body group stays field-by-field: {:?}",
        report.enum_constant_proof
    );
    assert!(
        report.text.contains("public static final p.Gs ONE;"),
        "{}",
        report.text
    );
}

/// Byte-patch one selected child's constructor forwarding (`iload_3` → `iconst_2`): the
/// result stays `java -Xverify:all`-valid, but the constructor no longer forwards its own
/// parameter, so the whole group must refuse instead of folding unfaithfully.
fn break_child_argument_forwarding(bytes: &[u8]) -> Vec<u8> {
    let pattern: &[u8] = &[0x2a, 0x2b, 0x1c, 0x1d, 0x01, 0xb7];
    let index = bytes
        .windows(pattern.len())
        .position(|window| window == pattern)
        .expect("the selected child constructor forwarding sequence exists");
    let mut changed = bytes.to_vec();
    changed[index + 3] = 0x05;
    changed
}

#[test]
fn broken_constructor_argument_forwarding_refuses_the_whole_group() {
    let entries = compiled_p_entries(&[("Combo.java", MIXED_COMBO_ENUM)]);
    let patched: Vec<(Vec<u8>, Vec<u8>)> = entries
        .into_iter()
        .map(|(name, bytes)| {
            if name == b"p/Combo$1.class" {
                (name, break_child_argument_forwarding(&bytes))
            } else {
                (name, bytes)
            }
        })
        .collect();
    let report = report(&patched, "p/Combo");
    assert!(matches!(
        &report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
    assert!(
        report.text.contains("public static final p.Combo ADD;"),
        "the broken group stays field-by-field: {}",
        report.text
    );
    assert!(!report.text.contains("ADD(1) {"));
}

#[test]
fn frozen_nested_matrix_jars_flip_exactly_the_nested_cells() {
    let nested_jar = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-01/inner-enum-args-patrol/nested-bodies-matrix/nested-iface-abs.jar"
    )
    .to_vec();
    let nested = report_from_jar_bytes(nested_jar.clone(), "p/Holder2$OpAbs");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &nested.enum_constant_proof
    else {
        panic!(
            "the frozen nested abstract enum must fold: {:?}",
            nested.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 2);
    assert!(nested.text.contains("ADD {"), "{}", nested.text);
    assert!(nested.text.contains("return arg1 + arg2;"));
    assert!(nested.text.contains("MUL {"));
    assert!(nested.text.contains("return arg1 * arg2;"));

    let toplevel = report_from_jar_bytes(nested_jar, "p/OpIface");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &toplevel.enum_constant_proof
    else {
        panic!(
            "the frozen top-level interface enum must fold: {:?}",
            toplevel.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 2);
    assert!(toplevel.text.contains("ADD {"), "{}", toplevel.text);

    let op_jar = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-01/inner-enum-args-patrol/nested-bodies-matrix/toplevel-op.jar"
    )
    .to_vec();
    let op = report_from_jar_bytes(op_jar, "demo/Op");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &op.enum_constant_proof
    else {
        panic!(
            "the frozen top-level abstract enum must fold: {:?}",
            op.enum_constant_proof
        );
    };
    assert_eq!(group.constants.len(), 2);
    assert!(op.text.contains("ADD {") && op.text.contains("MULTIPLY {"));
}

#[test]
fn user_dollar_named_toplevel_enum_keeps_its_toplevel_semantics() {
    let entries = compiled_p_entries(&[("Weird$Name.java", USER_DOLLAR_ENUM)]);
    let report = report(&entries, "p/Weird$Name");
    assert!(
        matches!(
            report.enum_constant_proof,
            crate::class_source::ClassSourceEnumConstantProof::Proved(
                crate::class_source::ProvedEnumConstantGroup::Body(_)
            )
        ),
        "a user `$`-named top-level enum is a top-level enum: {:?}",
        report.enum_constant_proof
    );
    assert!(report.text.contains("FIRST {"), "{}", report.text);
    assert!(report.text.contains("return 10;"));
    assert!(report.text.contains("SECOND {"));
    assert!(report.text.contains("return 20;"));
}

#[test]
fn multi_level_nested_enum_structural_semantics_are_registered() {
    let entries = compiled_p_entries(&[("TwoLevel.java", TWO_LEVEL_ENUM)]);
    let report = report(&entries, "p/TwoLevel$Middle$Deep");
    assert!(
        matches!(
            report.enum_constant_proof,
            crate::class_source::ClassSourceEnumConstantProof::Proved(
                crate::class_source::ProvedEnumConstantGroup::Body(_)
            )
        ),
        "registered structural behavior for A$B$C: {:?}",
        report.enum_constant_proof
    );
    assert!(report.text.contains("X {"), "{}", report.text);
    assert!(report.text.contains("Y {"));
}

#[test]
fn nested_enum_with_unproved_body_obligations_stays_field_by_field() {
    let entries = compiled_p_entries(&[("Holder3.java", DUAL_SHAPE_ENUM)]);
    let report = report(&entries, "p/Holder3$Dual");
    match &report.enum_constant_proof {
        crate::class_source::ClassSourceEnumConstantProof::Refused { reason } => {
            assert_eq!(
                reason, "a selected child lacks complete override bodies",
                "the dual abstract+interface shape keeps its obligation refusal"
            );
        }
        other => panic!("the dual shape must keep refusing: {other:?}"),
    }
    assert!(
        !report.text.contains("SQUARE {"),
        "an unproved nested shape keeps field-by-field presentation: {}",
        report.text
    );
    assert!(
        report
            .text
            .contains("public static final p.Holder3$Dual SQUARE;"),
        "the physical constant field stays: {}",
        report.text
    );
}

#[test]
fn nested_enum_projection_is_proved_and_budget_stop_is_atomic() {
    let entries = nested_enum_entries();
    let complete = report(&entries, "dt13/NestedShape");
    let class_source::ClassSourceNestedEnumFamily::Prepared {
        relation,
        child,
        projection: class_source::ClassSourceNestedEnumProjection::Projected { derived },
    } = &complete.nested_enum_family
    else {
        panic!(
            "two-level nested enum fixture is fully projected: {:?}",
            complete.nested_enum_family
        );
    };
    assert_eq!(relation.simple_name, "Major");
    assert!(complete.text.contains("public enum Major {"));
    assert!(complete.text.contains("public enum Minor {"));
    assert!(child.text.contains("public enum NestedShape$Major {"));
    assert_eq!(
        derived
            .iter()
            .filter(|projection| {
                projection.kind == class_source::MemberFamilyDerivedKind::NestedEnumDeclaration
            })
            .count(),
        2,
        "derived projections: {derived:#?}\ntext: {}",
        complete.text
    );
    assert_eq!(
        derived
            .iter()
            .filter(|projection| {
                projection.kind == class_source::MemberFamilyDerivedKind::NestedEnumTypeReference
            })
            .count(),
        2
    );
    assert!(derived.iter().any(|projection| {
        projection.anchors.iter().any(|anchor| {
            matches!(
                anchor,
                class_source::MemberFamilyPhysicalAnchor::EnumConstantGroup { .. }
            )
        })
    }));

    for (owner, major, minor) in [
        ("𐐀NestedShape", "Major", "Minor"),
        ("Root$Owner", "Node$Part", "Leaf$End"),
    ] {
        let renamed = nested_enum_entries_named(owner, major, minor);
        let projected = report(&renamed, &format!("dt13/{owner}"));
        let class_source::ClassSourceNestedEnumFamily::Prepared {
            child,
            projection: class_source::ClassSourceNestedEnumProjection::Projected { derived },
            ..
        } = &projected.nested_enum_family
        else {
            panic!(
                "faithful names preserve nested enum proofs: {:?}",
                projected.nested_enum_family
            );
        };
        assert!(
            projected.text.contains(&format!("public enum {major} {{")),
            "{}",
            projected.text
        );
        assert!(projected.text.contains(&format!("public enum {minor} {{")));
        assert!(projected.text.contains(&format!("{major}.FIRST")));
        assert!(projected.text.contains(&format!("{major}.{minor}.LEFT")));
        assert!(
            projected
                .text
                .contains(&format!("\"dt13.{owner}${major}\"")),
            "literals stay physical"
        );
        assert!(child.text.contains(&format!("{owner}${major}")));
        assert!(derived.iter().all(|projection| {
            projected
                .text
                .get(projection.start..projection.end)
                .is_some()
        }));
    }

    let mut wrong_enum_group = entries.clone();
    let major = wrong_enum_group
        .iter_mut()
        .find(|(name, _)| name == b"dt13/NestedShape$Major.class")
        .unwrap();
    major.1 = mutate_initializer_byte(&major.1, 10, 0xb2);
    let refused = report(&wrong_enum_group, "dt13/NestedShape");
    assert!(!refused.text.contains("public enum Major {"));
    assert!(matches!(
        refused.nested_enum_family,
        class_source::ClassSourceNestedEnumFamily::Refused { .. }
    ));
    assert!(
        refused
            .diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.code == "nested_enum_source_refused" })
    );

    // A child whose declared field table stops before its first field has no complete
    // constant-group certificate, even though the owner's InnerClasses row still names it.
    let mut truncated_fields = entries.clone();
    let major = truncated_fields
        .iter_mut()
        .find(|(name, _)| name == b"dt13/NestedShape$Major.class")
        .unwrap();
    let pool = class_constant_pool(&major.1, &budget()).unwrap();
    let class_header = pool
        .iter()
        .map(|entry| entry.span.start + entry.span.length)
        .max()
        .unwrap() as usize;
    let interfaces =
        u16::from_be_bytes([major.1[class_header + 6], major.1[class_header + 7]]) as usize;
    let field_table = class_header + 8 + interfaces * 2;
    assert!(u16::from_be_bytes([major.1[field_table], major.1[field_table + 1]]) > 0);
    major.1.truncate(field_table + 3);
    let truncated = report(&truncated_fields, "dt13/NestedShape");
    assert!(!truncated.text.contains("public enum Major {"));
    assert!(!matches!(
        truncated.nested_enum_family,
        class_source::ClassSourceNestedEnumFamily::Prepared {
            projection: class_source::ClassSourceNestedEnumProjection::Projected { .. },
            ..
        }
    ));

    let mut limits = budget().limits().clone();
    limits.output_bytes = complete.usage.output_bytes.saturating_sub(1);
    let stopped = report_with_budget(&entries, "dt13/NestedShape", Budget::new(limits));
    assert!(!stopped.text.contains("public enum Major {"));
    assert!(matches!(
        stopped.nested_enum_family,
        class_source::ClassSourceNestedEnumFamily::Prepared {
            projection: class_source::ClassSourceNestedEnumProjection::Refused { .. },
            ..
        }
    ));
    assert!(
        !matches!(stopped.execution, ExecutionReport::Complete { .. }),
        "complete usage {:?}; stopped usage {:?}",
        complete.usage,
        stopped.usage
    );
    assert!(
        stopped
            .diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.code.starts_with("budget_exceeded_") })
    );
}

fn run_enum_source(
    directory: &std::path::Path,
    label: &str,
    enum_name: &str,
    enum_source: Option<&str>,
    probe_source: &str,
    entries: &[(Vec<u8>, Vec<u8>)],
    debug: bool,
) -> String {
    let root = directory.join(label);
    let source_dir = root.join("source/demo");
    let classes = root.join("classes");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(classes.join("demo")).unwrap();
    let probe_file = source_dir.join("Probe.java");
    fs::write(&probe_file, probe_source).unwrap();
    for (name, bytes) in entries {
        let target_prefix = format!("demo/{enum_name}");
        if enum_source.is_none() || !name.starts_with(target_prefix.as_bytes()) {
            fs::write(classes.join(String::from_utf8_lossy(name).as_ref()), bytes).unwrap();
        }
    }
    let mut javac = Command::new("javac");
    javac
        .arg("--release")
        .arg("8")
        .arg(if debug { "-g" } else { "-g:none" })
        .arg("-cp")
        .arg(&classes)
        .arg("-d")
        .arg(&classes);
    if let Some(source) = enum_source {
        let enum_file = source_dir.join(format!("{enum_name}.java"));
        fs::write(&enum_file, source).unwrap();
        javac.arg(enum_file);
    }
    let compile = javac.arg(&probe_file).output().unwrap();
    assert!(
        compile.status.success(),
        "{label} {enum_name} javac: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(&classes)
        .arg("demo.Probe")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{label} {enum_name} java: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).unwrap()
}

#[test]
fn dt12_ascii_string_arguments_project_atomically_and_recompile() {
    const PROBE: &str = r#"package demo;
public class Probe {
    public static void main(String[] args) {
        System.out.println(DoubleOperations.TIMES.name() + "=" + DoubleOperations.TIMES.getOp()
            + ":" + DoubleOperations.TIMES.ordinal() + ":" + DoubleOperations.TIMES.apply(2, 3)
            + ":" + DoubleOperations.TIMES.getClass().getName());
        System.out.println(DoubleOperations.DIVIDE.name() + "=" + DoubleOperations.DIVIDE.getOp()
            + ":" + DoubleOperations.DIVIDE.ordinal() + ":" + DoubleOperations.DIVIDE.apply(10, 5)
            + ":" + DoubleOperations.DIVIDE.getClass().getName());
    }
}"#;
    let expected =
        "TIMES=*:0:6.0:demo.DoubleOperations$1\nDIVIDE=/:1:2.0:demo.DoubleOperations$2\n";
    for debug in [true, false] {
        let entries = compiled_double_operations(debug);
        let source_report = report(&entries, "demo/DoubleOperations");
        let crate::class_source::ClassSourceEnumConstantProof::Proved(
            crate::class_source::ProvedEnumConstantGroup::Body(group),
        ) = &source_report.enum_constant_proof
        else {
            panic!(
                "DT-12 must prove the exact two-string body group: {:?}",
                source_report.enum_constant_proof
            );
        };
        fn string_argument(constant: &crate::class_source::ProvedEnumBodyConstant) -> Option<&str> {
            match constant.source_arguments.as_slice() {
                [jarde_java::class_unit::channels::enum_unit::ProvedEnumUserArgument::StringLiteral(literal)] => {
                    Some(literal.value.as_str())
                }
                _ => None,
            }
        }
        assert_eq!(
            group
                .constants
                .iter()
                .map(|constant| string_argument(constant))
                .collect::<Vec<_>>(),
            vec![Some("*"), Some("/")]
        );
        assert!(
            group
                .constructor_text
                .as_deref()
                .is_some_and(|text| text.contains("DoubleOperations(java.lang.String arg0)"))
        );
        let text = &source_report.text;
        assert!(text.contains("TIMES(\"*\")"));
        assert!(text.contains("DIVIDE(\"/\")"));
        assert!(text.contains("private DoubleOperations(java.lang.String arg0)"));
        assert!(!text.contains("DoubleOperations$1 arg"));
        assert!(!text.contains("DoubleOperations$2 arg"));
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "jarde-dt12-projection-{}-{nonce}",
            std::process::id()
        ));
        let original = run_enum_source(
            &directory,
            "original",
            "DoubleOperations",
            None,
            PROBE,
            &entries,
            debug,
        );
        let projected = run_enum_source(
            &directory,
            "jarde",
            "DoubleOperations",
            Some(text),
            PROBE,
            &entries,
            debug,
        );
        assert_eq!(original, expected);
        assert_eq!(projected, original);
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn dt12_rejects_verifier_valid_ordinal_and_bridge_forwarding_changes() {
    const PROBE: &str = r#"package demo; public class Probe {
    public static void main(String[] args) {
        System.out.println(DoubleOperations.TIMES.name() + "=" + DoubleOperations.TIMES.getOp()
            + ":" + DoubleOperations.TIMES.ordinal());
    }
}"#;
    let entries = compiled_double_operations(false);
    let mut wrong_ordinal = entries.clone();
    let main = wrong_ordinal
        .iter_mut()
        .find(|(name, _)| name == b"demo/DoubleOperations.class")
        .unwrap();
    main.1 = mutate_initializer_byte(&main.1, 6, 0x04); // iconst_0 -> iconst_1
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "jarde-dt12-negative-{}-{nonce}",
        std::process::id()
    ));
    let run = run_enum_source(
        &directory,
        "ordinal",
        "DoubleOperations",
        None,
        PROBE,
        &wrong_ordinal,
        false,
    );
    assert_eq!(
        run, "TIMES=*:1\n",
        "-Xverify:all accepts the wrong but well-typed ordinal"
    );
    let ordinal_report = report(&wrong_ordinal, "demo/DoubleOperations");
    assert!(matches!(
        ordinal_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
    assert!(!ordinal_report.text.contains("TIMES(\"*\")"));

    let mut wrong_bridge = entries.clone();
    let child = wrong_bridge
        .iter_mut()
        .find(|(name, _)| name == b"demo/DoubleOperations$1.class")
        .unwrap();
    child.1 = mutate_constructor_byte(
        &child.1,
        b"(Ljava/lang/String;ILjava/lang/String;)V",
        3,
        0x2b, // forward enum name in the String argument slot
    );
    let run = run_enum_source(
        &directory,
        "bridge",
        "DoubleOperations",
        None,
        PROBE,
        &wrong_bridge,
        false,
    );
    assert_eq!(
        run, "TIMES=TIMES:0\n",
        "the verifier accepts the reference-to-reference substitution"
    );
    let bridge_report = report(&wrong_bridge, "demo/DoubleOperations");
    assert!(matches!(
        bridge_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
    assert!(!bridge_report.text.contains("TIMES(\"*\")"));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn dt12_rejects_non_ascii_nonliteral_and_three_constant_groups() {
    let non_ascii = DOUBLE_OPERATIONS.replace("TIMES(\"*\")", "TIMES(\"é\")");
    let non_ascii_entries = compiled_double_operations_source(false, &non_ascii);
    let non_ascii_report = report(&non_ascii_entries, "demo/DoubleOperations");
    assert!(matches!(
        non_ascii_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
    assert!(!non_ascii_report.text.contains("TIMES(\"é\")"));

    let expression = DOUBLE_OPERATIONS.replace("TIMES(\"*\")", "TIMES(\"*\".trim())");
    let expression_entries = compiled_double_operations_source(false, &expression);
    let expression_report = report(&expression_entries, "demo/DoubleOperations");
    assert!(matches!(
        expression_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
    assert!(!expression_report.text.contains("TIMES(\"*\")"));

    let three = DOUBLE_OPERATIONS.replace(
        "    };\n\n    private final String op;",
        "    },\n    EXTRA(\"+\") {\n        @Override\n        public double apply(double x, double y) { return x + y; }\n    };\n\n    private final String op;",
    );
    let three_entries = compiled_double_operations_source(false, &three);
    let three_report = report(&three_entries, "demo/DoubleOperations");
    assert!(matches!(
        three_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Proved { .. }
    ));
    assert!(three_report.text.contains("EXTRA(\"+\")"));
}

/// The labeled twin of the DT-12 anchor: structurally the same two-constant anonymous-body
/// enum, but the String source argument lands in a field named `label`, never `op`. The
/// field name is the one variable this proof must take from the constructor bytecode, so
/// the projection spells the assignment with the proved name.
const LABELED_OPS: &str = r#"package demo;

public enum LabeledOps implements IOps {
    TIMES("*") {
        @Override
        public double apply(double x, double y) {
            return x * y;
        }
    },
    DIVIDE("/") {
        @Override
        public double apply(double x, double y) {
            return x / y;
        }
    };

    private final String label;

    LabeledOps(String label) {
        this.label = label;
    }

    public String getLabel() {
        return label;
    }
}
"#;

#[test]
fn labeled_field_name_string_bodies_project_from_the_proved_name() {
    const PROBE: &str = r#"package demo;
public class Probe {
    public static void main(String[] args) {
        System.out.println(LabeledOps.TIMES.name() + "=" + LabeledOps.TIMES.getLabel()
            + ":" + LabeledOps.TIMES.ordinal() + ":" + LabeledOps.TIMES.apply(2, 3)
            + ":" + LabeledOps.TIMES.getClass().getName());
        System.out.println(LabeledOps.DIVIDE.name() + "=" + LabeledOps.DIVIDE.getLabel()
            + ":" + LabeledOps.DIVIDE.ordinal() + ":" + LabeledOps.DIVIDE.apply(10, 5)
            + ":" + LabeledOps.DIVIDE.getClass().getName());
    }
}"#;
    let expected = "TIMES=*:0:6.0:demo.LabeledOps$1\nDIVIDE=/:1:2.0:demo.LabeledOps$2\n";
    for debug in [true, false] {
        let entries = compiled_enum_body_source(debug, "LabeledOps", LABELED_OPS);
        let source_report = report(&entries, "demo/LabeledOps");
        let crate::class_source::ClassSourceEnumConstantProof::Proved(
            crate::class_source::ProvedEnumConstantGroup::Body(_),
        ) = &source_report.enum_constant_proof
        else {
            panic!(
                "the labeled String-arg group must prove: {:?}",
                source_report.enum_constant_proof
            );
        };
        let text = &source_report.text;
        assert!(text.contains("TIMES(\"*\")"), "{}", text);
        assert!(text.contains("DIVIDE(\"/\")"), "{}", text);
        assert!(
            text.contains("private LabeledOps(java.lang.String arg0)"),
            "{}",
            text
        );
        assert!(text.contains("this.label = arg0;"), "{}", text);
        assert!(!text.contains("this.op = arg0;"), "{}", text);
        assert!(
            !text.contains("public static final demo.LabeledOps TIMES;"),
            "{}",
            text
        );
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "jarde-labeled-projection-{}-{nonce}",
            std::process::id()
        ));
        let original = run_enum_source(
            &directory,
            "labeled-original",
            "LabeledOps",
            None,
            PROBE,
            &entries,
            debug,
        );
        let projected = run_enum_source(
            &directory,
            "labeled-jarde",
            "LabeledOps",
            Some(text),
            PROBE,
            &entries,
            debug,
        );
        assert_eq!(original, expected);
        assert_eq!(projected, original);
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn a_second_unwritten_string_field_leaves_the_proved_target_unique() {
    // The relaxation this proof names: two String instance fields, one written. The write
    // target is unique, so the projection accepts; the ambiguity gate fires only when the
    // written target itself is not one field.
    let two_fields = DOUBLE_OPERATIONS.replace(
        "    private final String op;",
        "    private final String op;\n\n    private String spare;",
    );
    assert!(
        two_fields.contains("private String spare;"),
        "fixture text drifted"
    );
    let entries = compiled_double_operations_source(false, &two_fields);
    let source_report = report(&entries, "demo/DoubleOperations");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(_) =
        &source_report.enum_constant_proof
    else {
        panic!(
            "one written target must prove: {:?}",
            source_report.enum_constant_proof
        );
    };
    assert!(source_report.text.contains("this.op = arg0;"));
    assert!(
        source_report
            .text
            .contains("private java.lang.String spare;")
    );
}

#[test]
fn string_constructor_negatives_refuse_loudly() {
    let entries = compiled_double_operations(false);
    const STRING_CTOR: &[u8] = b"(Ljava/lang/String;ILjava/lang/String;)V";

    // The constructor stores the argument into a second String field: the written target is
    // no longer one field, so the shape proof refuses the whole group.
    let two_stores = DOUBLE_OPERATIONS
        .replace(
            "    private final String op;",
            "    private final String op;\n\n    private String spare;",
        )
        .replace(
            "        this.op = op;",
            "        this.op = op;\n        this.spare = op;",
        );
    assert!(
        two_stores.contains("this.spare = op;") && two_stores.contains("private String spare;"),
        "fixture text drifted"
    );
    let two_store_entries = compiled_double_operations_source(false, &two_stores);
    let two_store_report = report(&two_store_entries, "demo/DoubleOperations");
    assert!(matches!(
        two_store_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
    assert!(!two_store_report.text.contains("TIMES(\"*\")"));

    // A broken constructor instruction shape: the store is no longer the pure one-field
    // store, and the Code no longer reads as the complete canonical shape.
    for (bci, opcode) in [(2usize, 0x04u8), (6, 0xb6)] {
        let mut changed = entries.clone();
        let main = &mut changed
            .iter_mut()
            .find(|(name, _)| name == b"demo/DoubleOperations.class")
            .unwrap()
            .1;
        *main = mutate_constructor_byte(main, STRING_CTOR, bci as u32, opcode);
        let changed_report = report(&changed, "demo/DoubleOperations");
        assert!(
            !matches!(
                changed_report.enum_constant_proof,
                crate::class_source::ClassSourceEnumConstantProof::Proved { .. }
            ),
            "constructor edit at {bci} must not prove"
        );
        assert!(!changed_report.text.contains("TIMES(\"*\")"));
    }
}

/// One physical member record with the given raw name, descriptor and access flags. The
/// constructor identity proof reads only these three facts.
fn member_record(name: &[u8], descriptor: &[u8], access_flags: u16) -> MemberHeader {
    let jvm_string = |text: &[u8]| {
        serde_json::from_value::<JvmString>(serde_json::json!({
            "raw": text,
            "utf16": text.iter().map(|byte| *byte as u16).collect::<Vec<_>>(),
            "escaped": String::from_utf8_lossy(text),
        }))
        .unwrap()
    };
    MemberHeader {
        name: jvm_string(name),
        descriptor: jvm_string(descriptor),
        access_flags,
        attributes: Vec::new(),
    }
}

/// The canonical eight-instruction String-argument constructor candidate with its store
/// targeting `field_name`.
fn string_constructor_candidate(
    field_name: &[u8],
    field_descriptor: &[u8],
    owner: &[u8],
) -> jarde_java::class_unit::channels::enum_unit::EnumMethodCodeCandidate {
    use jarde_java::class_unit::channels::enum_unit::{EnumCodeInstruction, EnumCodeReference};
    let reference = |index: usize| {
        (index == 3)
            .then(|| EnumCodeReference::Method {
                owner: b"java/lang/Enum".to_vec(),
                name: b"<init>".to_vec(),
                descriptor: b"(Ljava/lang/String;I)V".to_vec(),
                interface: false,
            })
            .or_else(|| {
                (index == 6).then(|| EnumCodeReference::Field {
                    owner: owner.to_vec(),
                    name: field_name.to_vec(),
                    descriptor: field_descriptor.to_vec(),
                })
            })
    };
    let opcodes = [0x2au8, 0x2b, 0x1c, 0xb7, 0x2a, 0x2d, 0xb5, 0xb1];
    let locals: [Option<u16>; 8] = [
        Some(0),
        Some(1),
        Some(2),
        None,
        Some(0),
        Some(3),
        None,
        None,
    ];
    jarde_java::class_unit::channels::enum_unit::EnumMethodCodeCandidate {
        table_index: 0,
        member: None,
        complete: true,
        exception_handler_count: 0,
        instructions: opcodes
            .iter()
            .enumerate()
            .map(|(index, opcode)| EnumCodeInstruction {
                // The real BCI layout: three 1-byte loads, the 3-byte super call, two
                // 1-byte loads, the 3-byte store, and the bare return.
                bci: [0, 1, 2, 3, 6, 7, 8, 11][index],
                width: if *opcode == 0xb7 || *opcode == 0xb5 {
                    3
                } else {
                    1
                },
                opcode: *opcode,
                immediate: None,
                local: locals[index],
                increment: None,
                interface_count: None,
                reference: reference(index),
                branch_target_bci: None,
            })
            .collect(),
        member_uses: Vec::new(),
    }
}

#[test]
fn string_constructor_identity_binds_the_written_field_and_refuses_everything_else() {
    let entries = compiled_enum_body_source(false, "LabeledOps", LABELED_OPS);
    let definition = report(&entries, "demo/LabeledOps").report.class;
    let member_record_ctor = member_record(
        b"<init>",
        b"(Ljava/lang/String;ILjava/lang/String;)V",
        0x0002,
    );
    let identity = member_identity(&definition, &member_record_ctor);
    let candidate = |field_name: &[u8], field_descriptor: &[u8], owner: &[u8]| {
        let mut built = string_constructor_candidate(field_name, field_descriptor, owner);
        built.member = Some(identity.clone());
        built
    };
    let member = PendingEnumConstantBodyMember {
        table_index: 0,
        name: b"<init>".to_vec(),
        descriptor: b"(Ljava/lang/String;ILjava/lang/String;)V".to_vec(),
        access_flags: 0x0002,
        has_code: true,
        access_marker_owner: None,
    };
    let fields = [
        member_record(b"TIMES", b"Ldemo/LabeledOps;", 0x4019),
        member_record(b"DIVIDE", b"Ldemo/LabeledOps;", 0x4019),
        member_record(b"label", b"Ljava/lang/String;", 0x0012),
        member_record(b"$VALUES", b"[Ldemo/LabeledOps;", 0x1018),
    ];

    // The proven binding: the store's field resolves to the field table index, with the
    // raw name and descriptor carried for the emission stage.
    let edge = prove_enum_string_constructor_candidate(
        &[candidate(
            b"label",
            b"Ljava/lang/String;",
            b"demo/LabeledOps",
        )],
        &member,
        &identity,
        b"demo/LabeledOps",
        &fields,
    )
    .expect("the canonical store proves");
    let assigned = edge
        .assigned_field
        .expect("the edge carries the field identity");
    assert_eq!(assigned.index, 2);
    assert_eq!(assigned.name, b"label");
    assert_eq!(assigned.descriptor, b"Ljava/lang/String;");

    // A store whose target type is not the String field: refused before any field search.
    let error = prove_enum_string_constructor_candidate(
        &[candidate(
            b"$VALUES",
            b"[Ldemo/LabeledOps;",
            b"demo/LabeledOps",
        )],
        &member,
        &identity,
        b"demo/LabeledOps",
        &fields,
    )
    .expect_err("a non-String store target is refused");
    assert_eq!(
        error,
        "the String constructor does not preserve Enum and the assigned field semantics"
    );

    // A store whose owner is another class: refused the same way.
    let error = prove_enum_string_constructor_candidate(
        &[candidate(
            b"label",
            b"Ljava/lang/String;",
            b"demo/LabeledOps$1",
        )],
        &member,
        &identity,
        b"demo/LabeledOps",
        &fields,
    )
    .expect_err("a foreign owner is refused");
    assert_eq!(
        error,
        "the String constructor does not preserve Enum and the assigned field semantics"
    );

    // The written name/descriptor pair matches no field record: refused.
    let error = prove_enum_string_constructor_candidate(
        &[candidate(
            b"absent",
            b"Ljava/lang/String;",
            b"demo/LabeledOps",
        )],
        &member,
        &identity,
        b"demo/LabeledOps",
        &fields,
    )
    .expect_err("an absent target is refused");
    assert_eq!(
        error,
        "the String constructor's assigned field target is absent or ambiguous"
    );

    // Two field records carry the written name and descriptor: the target is not one field.
    let doubled = [
        member_record(b"label", b"Ljava/lang/String;", 0x0012),
        member_record(b"label", b"Ljava/lang/String;", 0x0012),
    ];
    let error = prove_enum_string_constructor_candidate(
        &[candidate(
            b"label",
            b"Ljava/lang/String;",
            b"demo/LabeledOps",
        )],
        &member,
        &identity,
        b"demo/LabeledOps",
        &doubled,
    )
    .expect_err("an ambiguous target is refused");
    assert_eq!(
        error,
        "the String constructor's assigned field target is absent or ambiguous"
    );

    // A static or enum-flagged record never counts as the store target, so a store that
    // only matches those refuses instead of binding one.
    let flagged = [
        member_record(b"label", b"Ljava/lang/String;", 0x0018),
        member_record(b"label", b"Ljava/lang/String;", 0x4012),
    ];
    let error = prove_enum_string_constructor_candidate(
        &[candidate(
            b"label",
            b"Ljava/lang/String;",
            b"demo/LabeledOps",
        )],
        &member,
        &identity,
        b"demo/LabeledOps",
        &flagged,
    )
    .expect_err("static and enum-flagged records are not store targets");
    assert_eq!(
        error,
        "the String constructor's assigned field target is absent or ambiguous"
    );

    // And a store reference that never resolved: refused before the identity work.
    let mut unresolved = candidate(b"label", b"Ljava/lang/String;", b"demo/LabeledOps");
    unresolved.instructions[6].reference = None;
    let error = prove_enum_string_constructor_candidate(
        &[unresolved],
        &member,
        &identity,
        b"demo/LabeledOps",
        &fields,
    )
    .expect_err("an unresolved store is refused");
    assert_eq!(
        error,
        "the String constructor does not preserve Enum and the assigned field semantics"
    );
}

#[test]
fn dt12_output_budget_and_precancellation_publish_no_partial_group() {
    let entries = compiled_double_operations(false);
    let complete = report(&entries, "demo/DoubleOperations");
    let mut limits = budget().limits().clone();
    limits.output_bytes = complete.usage.output_bytes.saturating_sub(1);
    let low = report_with_budget(&entries, "demo/DoubleOperations", Budget::new(limits));
    assert!(matches!(
        low.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Stopped { .. }
    ));
    assert!(!low.text.contains("TIMES(\"*\")"));
    assert!(!low.text.contains("DIVIDE(\"/\")"));

    let cancellation = jarde_reader::budget::CancellationToken::new();
    cancellation.cancel();
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &complete.enum_constant_proof
    else {
        panic!("the uncancelled DT-12 fixture has a complete proof");
    };
    let shape = &complete.relations[0].group_shape;
    let error = match class_source::prepare_enum_constant_body_source_projection(
        complete.declaration.as_ref().unwrap(),
        &complete.fields,
        &complete.methods,
        &complete.enum_constructor_signatures,
        group,
        shape,
        &mut Budget::with_cancellation_token(budget().limits().clone(), cancellation),
    ) {
        Err(error) => error,
        Ok(_) => panic!("pre-cancelled output cannot publish the body projection"),
    };
    assert!(matches!(error, Error::Cancelled { .. }));
    assert!(complete.text.contains("TIMES(\"*\")"));
    assert!(complete.text.contains("DIVIDE(\"/\")"));
}

#[test]
fn proved_enum_bodies_recompile_and_match_original_and_jadx_behavior() {
    const OP_PROBE: &str = r#"package demo;
public class Probe {
    public static void main(String[] args) {
        Op[] first = Op.values(); Op[] second = Op.values();
        System.out.println("arraysDistinct=" + (first != second));
        System.out.println("instancesStable=" + (first[0] == second[0]));
        for (Op value : first) System.out.println(value.name() + ":" + value.ordinal()
            + ":" + value.tag() + ":" + value.apply(7, 3)
            + ":" + (value.getClass() == Op.class)
            + ":" + value.getDeclaringClass().getSimpleName());
        try { Op.valueOf("MISSING"); System.out.println("missing=accepted"); }
        catch (IllegalArgumentException expected) { System.out.println("missing=IllegalArgumentException"); }
    }
}"#;
    const MIXED_PROBE: &str = r#"package demo;
public class Probe {
    public static void main(String[] args) {
        Mixed[] first = Mixed.values(); Mixed[] second = Mixed.values();
        System.out.println("arraysDistinct=" + (first != second));
        System.out.println("instancesStable=" + (first[0] == second[0]));
        for (Mixed value : first) System.out.println(value.name() + ":" + value.ordinal()
            + ":" + value.value() + ":" + (value.getClass() == Mixed.class)
            + ":" + value.getDeclaringClass().getSimpleName());
        try { Mixed.valueOf("MISSING"); System.out.println("missing=accepted"); }
        catch (IllegalArgumentException expected) { System.out.println("missing=IllegalArgumentException"); }
    }
}"#;
    for debug in [true, false] {
        let entries = compiled_entries(debug);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "jarde-enum-body-projection-{}-{nonce}-{}",
            std::process::id(),
            NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mode = if debug { "g" } else { "g-none" };
        for (name, probe, expected) in [
            (
                "Op",
                OP_PROBE,
                "arraysDistinct=true\ninstancesStable=true\nADD:0:ADD:0:10:false:Op\nMULTIPLY:1:MULTIPLY:1:21:false:Op\nmissing=IllegalArgumentException\n",
            ),
            (
                "Mixed",
                MIXED_PROBE,
                "arraysDistinct=true\ninstancesStable=true\nSPECIAL:0:7:false:Mixed\nPLAIN:1:0:true:Mixed\nmissing=IllegalArgumentException\n",
            ),
        ] {
            let original = run_enum_source(
                &directory,
                &format!("{name}-original"),
                name,
                None,
                probe,
                &entries,
                debug,
            );
            assert_eq!(original, expected);
            let jadx_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/enum-constant-specific-body/outputs/{mode}/jadx-source/demo/{name}.java"
            ));
            let jadx_source = fs::read_to_string(jadx_path).unwrap();
            let jadx = run_enum_source(
                &directory,
                &format!("{name}-jadx"),
                name,
                Some(&jadx_source),
                probe,
                &entries,
                debug,
            );
            let jarde_source = report(&entries, &format!("demo/{name}")).report.text;
            let jarde = run_enum_source(
                &directory,
                &format!("{name}-jarde"),
                name,
                Some(&jarde_source),
                probe,
                &entries,
                debug,
            );
            assert_eq!(jadx, original, "{name}, debug={debug}");
            assert_eq!(jarde, original, "{name}, debug={debug}");
        }
        fs::remove_dir_all(directory).unwrap();
    }
}

fn mutate_anonymous_outer_index(bytes: &[u8], child: &[u8], outer: &[u8]) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let shells: Vec<_> = facts
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"InnerClasses")
        .cloned()
        .collect();
    let context =
        class_source::read_class_source_assembly_context(bytes, &shells, &pool, &mut read_budget)
            .unwrap();
    let row = context
        .inner_classes
        .iter()
        .position(|inner| {
            jarde_reader::classfile::cp_class_name(&pool, inner.class_index)
                .is_ok_and(|name| name.0 == child)
        })
        .unwrap();
    assert_eq!(context.inner_classes[row].outer_class_index, 0);
    let outer_index = (1..pool.len())
        .find_map(|index| {
            let index = u16::try_from(index).ok()?;
            jarde_reader::classfile::cp_class_name(&pool, index)
                .ok()
                .filter(|name| name.0 == outer)
                .map(|_| index)
        })
        .unwrap();
    let attribute = shells
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"InnerClasses")
        .unwrap();
    let outer_offset = usize::try_from(attribute.content_span.start).unwrap() + 2 + row * 8 + 2;
    let mut changed = bytes.to_vec();
    changed[outer_offset..outer_offset + 2].copy_from_slice(&outer_index.to_be_bytes());
    changed
}

fn mutate_method_flags(
    bytes: &[u8],
    target_name: &[u8],
    target_descriptor: &[u8],
    clear: u16,
) -> Vec<u8> {
    let mut changed = bytes.to_vec();
    let cp_count = u16::from_be_bytes([changed[8], changed[9]]) as usize;
    let mut offset = 10usize;
    let mut utf8 = vec![None; cp_count];
    let mut index = 1usize;
    while index < cp_count {
        let tag = changed[offset];
        offset += 1;
        match tag {
            1 => {
                let length = u16::from_be_bytes([changed[offset], changed[offset + 1]]) as usize;
                offset += 2;
                utf8[index] = Some(changed[offset..offset + length].to_vec());
                offset += length;
            }
            3 | 4 => offset += 4,
            5 | 6 => {
                offset += 8;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => offset += 2,
            9 | 10 | 11 | 12 | 17 | 18 => offset += 4,
            15 => offset += 3,
            _ => panic!("unknown constant-pool tag {tag}"),
        }
        index += 1;
    }
    offset += 6;
    let interfaces = u16::from_be_bytes([changed[offset], changed[offset + 1]]) as usize;
    offset += 2 + interfaces * 2;
    let fields = u16::from_be_bytes([changed[offset], changed[offset + 1]]) as usize;
    offset += 2;
    for _ in 0..fields {
        offset = skip_member(&changed, offset);
    }
    let methods = u16::from_be_bytes([changed[offset], changed[offset + 1]]) as usize;
    offset += 2;
    for _ in 0..methods {
        let flags_offset = offset;
        let flags = u16::from_be_bytes([changed[offset], changed[offset + 1]]);
        let name_index = u16::from_be_bytes([changed[offset + 2], changed[offset + 3]]) as usize;
        let descriptor_index =
            u16::from_be_bytes([changed[offset + 4], changed[offset + 5]]) as usize;
        let member_name = utf8[name_index].as_deref().unwrap();
        let member_descriptor = utf8[descriptor_index].as_deref().unwrap();
        if member_name == target_name && member_descriptor == target_descriptor {
            changed[flags_offset..flags_offset + 2]
                .copy_from_slice(&(flags & !clear).to_be_bytes());
            return changed;
        }
        offset = skip_member(&changed, offset);
    }
    panic!("target method was absent from the class file");
}

fn skip_member(bytes: &[u8], mut offset: usize) -> usize {
    offset += 6;
    let attributes = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as usize;
    offset += 2;
    for _ in 0..attributes {
        let length = u32::from_be_bytes(bytes[offset + 2..offset + 6].try_into().unwrap()) as usize;
        offset += 6 + length;
    }
    offset
}

fn mutate_initializer_constructor_owner(
    bytes: &[u8],
    constructor_bci: u32,
    new_owner: &[u8],
) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let method_ref = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
                jarde_reader::classfile::CpEntryKind::MethodRef { owner, name, descriptor, .. }
                    if owner.0 == new_owner && name.0 == b"<init>" && descriptor.0 == b"(Ljava/lang/String;I)V")
        })
        .expect("the enum private constructor reference exists")
        .index;
    let clinit = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<clinit>")
        .unwrap();
    let code = clinit
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .unwrap();
    let code_offset = usize::try_from(code.content_span.start).unwrap() + 8;
    let operand_offset = code_offset + constructor_bci as usize + 1;
    let mut changed = bytes.to_vec();
    changed[operand_offset..operand_offset + 2].copy_from_slice(&method_ref.to_be_bytes());
    changed
}

fn mutate_initializer_new_owner(bytes: &[u8], new_bci: u32, new_owner: &[u8]) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let class_index = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
                jarde_reader::classfile::CpEntryKind::Class { name, .. }
                    if name.0 == new_owner)
        })
        .expect("the other anonymous child class reference exists")
        .index;
    let clinit = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<clinit>")
        .unwrap();
    let code = clinit
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .unwrap();
    let operand_offset =
        usize::try_from(code.content_span.start).unwrap() + 8 + new_bci as usize + 1;
    let mut changed = bytes.to_vec();
    changed[operand_offset..operand_offset + 2].copy_from_slice(&class_index.to_be_bytes());
    changed
}

fn mutate_initializer_byte(bytes: &[u8], bci: u32, byte: u8) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let code = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<clinit>")
        .unwrap()
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .unwrap();
    let mut changed = bytes.to_vec();
    changed[usize::try_from(code.content_span.start).unwrap() + 8 + bci as usize] = byte;
    changed
}

fn mutate_constructor_byte(bytes: &[u8], descriptor: &[u8], bci: u32, byte: u8) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let code = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>" && method.descriptor.raw().0 == descriptor)
        .unwrap()
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .unwrap();
    let mut changed = bytes.to_vec();
    changed[usize::try_from(code.content_span.start).unwrap() + 8 + bci as usize] = byte;
    changed
}

fn rename_single_utf8(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    assert_eq!(old.len(), new.len());
    let mut encoded = u16::try_from(old.len()).unwrap().to_be_bytes().to_vec();
    encoded.extend_from_slice(old);
    let mut changed = bytes.to_vec();
    let positions: Vec<_> = changed
        .windows(encoded.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == encoded).then_some(index))
        .collect();
    assert_eq!(positions.len(), 1);
    changed[positions[0] + 2..positions[0] + 2 + old.len()].copy_from_slice(new);
    changed
}

fn mutate_constructor_call_target(
    bytes: &[u8],
    descriptor: &[u8],
    bci: u32,
    target_owner: &[u8],
) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let target = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
            jarde_reader::classfile::CpEntryKind::MethodRef { owner, name, descriptor, .. }
                if owner.0 == target_owner && name.0 == b"<init>"
                    && descriptor.0 == b"(Ljava/lang/String;I)V")
        })
        .unwrap();
    let code = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>" && method.descriptor.raw().0 == descriptor)
        .unwrap()
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .unwrap();
    let offset = usize::try_from(code.content_span.start).unwrap() + 8 + bci as usize + 1;
    let mut changed = bytes.to_vec();
    changed[offset..offset + 2].copy_from_slice(&target.index.to_be_bytes());
    changed
}

fn mutate_initializer_name_argument(bytes: &[u8], argument_bci: u32, name: &[u8]) -> Vec<u8> {
    let read_budget = budget();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let string_index = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
                jarde_reader::classfile::CpEntryKind::String { value, .. }
                    if value.0 == name)
        })
        .unwrap()
        .index;
    assert!(string_index <= u16::from(u8::MAX));
    mutate_initializer_byte(bytes, argument_bci + 1, string_index as u8)
}

fn mutate_values_factory_field(bytes: &[u8], field_bci: u32, field_name: &[u8]) -> Vec<u8> {
    let mut read_budget = budget();
    let facts = class_member_facts(bytes, &mut read_budget).unwrap();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let field_index = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
                jarde_reader::classfile::CpEntryKind::FieldRef { owner, name, .. }
                    if owner.0 == b"demo/Op" && name.0 == field_name)
        })
        .unwrap()
        .index;
    let code = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"$values")
        .unwrap()
        .attributes
        .iter()
        .find(|attribute| attribute.name.raw().0 == b"Code")
        .unwrap();
    let offset = usize::try_from(code.content_span.start).unwrap() + 8 + field_bci as usize + 1;
    let mut changed = bytes.to_vec();
    changed[offset..offset + 2].copy_from_slice(&field_index.to_be_bytes());
    changed
}

fn mutate_child_super_call_owner(bytes: &[u8], new_owner: &[u8]) -> Vec<u8> {
    let read_budget = budget();
    let pool = class_constant_pool(bytes, &read_budget).unwrap();
    let class_index = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
                jarde_reader::classfile::CpEntryKind::Class { name, .. }
                    if name.0 == new_owner)
        })
        .expect("the marker child class reference exists")
        .index;
    let call = pool
        .iter()
        .find(|entry| {
            matches!(&entry.kind,
                jarde_reader::classfile::CpEntryKind::MethodRef { owner, name, .. }
                    if owner.0 == b"demo/Op" && name.0 == b"<init>")
        })
        .expect("the child constructor's super call exists");
    let offset = usize::try_from(call.span.start).unwrap() + 1;
    let mut changed = bytes.to_vec();
    changed[offset..offset + 2].copy_from_slice(&class_index.to_be_bytes());
    changed
}

fn assert_positive(entries: &[(Vec<u8>, Vec<u8>)], debug: bool) {
    for (class, expected) in [("demo/Op", 2), ("demo/Mixed", 1), ("demo/Plain", 0)] {
        let source_report = report(entries, class);
        assert_eq!(
            source_report.relations.len(),
            expected,
            "{class}, debug={debug}"
        );
        for relation in &source_report.relations {
            let edge = relation.constructor_bridge.as_ref().unwrap();
            assert_eq!(edge.caller.owner, relation.subclass);
            assert_eq!(edge.call_bci, 4);
            assert_eq!(edge.target_owner, class.as_bytes());
            assert_eq!(
                relation
                    .group_shape
                    .constructor_chain
                    .as_ref()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                relation
                    .group_shape
                    .direct_constant_bcis
                    .as_ref()
                    .unwrap()
                    .len(),
                usize::from(class == "demo/Mixed")
            );
            assert_eq!(relation.use_census.scans.len(), 1, "{class}, debug={debug}");
            let scan = &relation.use_census.scans[0];
            assert!(!scan.has_more);
            assert_eq!(
                scan.artifact_structural_state,
                CoverageState::CompleteWithinSchema
            );
            assert_eq!(scan.unknown_candidates, 0);
            assert!(scan.unsupported_categories_empty);
            assert!(matches!(scan.execution, ExecutionReport::Complete { .. }));
            assert!(scan.hits.iter().any(|item| {
                matches!(&item.location, Location::Code { bci, .. }
                    if *bci == relation.allocation_bci)
                    && item.operation == jarde_java::port::CensusOperation::New
            }));
            assert!(scan.hits.iter().any(|item| {
                matches!(&item.location, Location::Code { bci, .. }
                    if *bci == relation.constructor_bci)
                    && item.operation == jarde_java::port::CensusOperation::InvokeSpecial
            }));
            // The unique access constructor marker and the selected sibling's unique
            // anonymous InnerClasses row are compiler structure, not a second allocation.
            assert!(relation.use_census.exclusive, "{class}, debug={debug}");
        }
        if expected == 0 {
            assert!(
                matches!(
                    source_report.enum_constant_proof,
                    crate::class_source::ClassSourceEnumConstantProof::Proved(
                        crate::class_source::ProvedEnumConstantGroup::Ordinary(_)
                    ) | crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
                ),
                "plain constants may prove only as an ordinary group or refuse body recovery: {class}: {:?}",
                source_report.enum_constant_proof
            );
        } else {
            let crate::class_source::ClassSourceEnumConstantProof::Proved(
                crate::class_source::ProvedEnumConstantGroup::Body(group),
            ) = &source_report.enum_constant_proof
            else {
                panic!(
                    "the complete body group must prove: {class}: {:?}",
                    source_report.enum_constant_proof
                );
            };
            assert_eq!(group.constants.len(), 2);
            assert_eq!(
                group
                    .constants
                    .iter()
                    .filter(|constant| constant.subclass.is_some())
                    .count(),
                expected
            );
            assert_eq!(
                group
                    .constants
                    .iter()
                    .map(|constant| constant.field_index)
                    .collect::<Vec<_>>(),
                vec![0, 1]
            );
            assert_eq!(
                group
                    .constants
                    .iter()
                    .map(|constant| constant.constructor_bci)
                    .collect::<Vec<_>>(),
                vec![7, 20]
            );
        }
        match class {
            "demo/Op" => {
                assert!(
                    source_report.text.contains("ADD {")
                        && source_report.text.contains("MULTIPLY {")
                );
            }
            "demo/Mixed" => {
                assert!(
                    source_report.text.contains("SPECIAL {")
                        && source_report.text.contains("    PLAIN;")
                );
            }
            _ => assert!(!source_report.text.contains("READY {")),
        }
        assert_eq!(
            source_report
                .text
                .matches("selected enum child definition")
                .count(),
            expected,
            "{class}, debug={debug}"
        );
        if expected == 0 {
            let constructors: Vec<_> = source_report
                .methods
                .iter()
                .filter(|method| method.item.name.raw().0 == b"<init>")
                .collect();
            assert_eq!(constructors.len(), 1, "{class}, debug={debug}");
            assert_eq!(
                constructors[0].item.descriptor.raw().0,
                b"(Ljava/lang/String;I)V"
            );
            assert!(
                source_report
                    .enum_constructor_signatures
                    .of(&constructors[0].item.identity, constructors[0].item.index)
                    .source_tail()
                    == crate::class_source::EnumConstructorSourceTail::NoArg
            );
            assert_eq!(constructors[0].item.access_flags & 0x1000, 0);
        } else {
            let first_shape = &source_report.relations[0].group_shape;
            assert_eq!(
                first_shape.initializer_prefix,
                Ok(PendingEnumConstantBodyInitializerPrefix {
                    constant_field_write_bcis: vec![10, 23],
                    values_factory_element_bcis: vec![6, 12],
                    values_factory_call_bci: 26,
                    values_field_write_bci: 29,
                    prefix_end_bci: 32,
                    source_arguments: vec![Vec::new(), Vec::new()],
                }),
                "exact <clinit> prefix for {class}, debug={debug}"
            );
            assert_eq!(
                first_shape.enum_access_flags & 0x0400 != 0,
                class == "demo/Op"
            );
            assert_eq!(first_shape.constants.len(), 2);
            assert_eq!(
                first_shape
                    .constants
                    .iter()
                    .map(|constant| constant.field_name.as_slice())
                    .collect::<Vec<_>>(),
                if class == "demo/Op" {
                    vec![b"ADD".as_slice(), b"MULTIPLY".as_slice()]
                } else {
                    vec![b"SPECIAL".as_slice(), b"PLAIN".as_slice()]
                }
            );
            assert_eq!(
                first_shape
                    .constants
                    .iter()
                    .map(|constant| (constant.field_index, constant.expected_ordinal))
                    .collect::<Vec<_>>(),
                vec![(0, 0), (1, 1)]
            );
            assert!(first_shape.constants.iter().all(|constant| {
                constant.source_parameters.is_empty()
                    && constant.constructor_descriptor == b"(Ljava/lang/String;I)V"
                    && constant.constructor_owner == constant.allocation_owner
            }));
            assert_eq!(first_shape.constructors.len(), 2);
            let access_constructors: Vec<_> = first_shape
                .constructors
                .iter()
                .filter(|constructor| constructor.access_flags == 0x1000)
                .collect();
            assert_eq!(access_constructors.len(), 1);
            assert!(access_constructors[0].has_code);
            let marker_owner =
                enum_access_constructor_marker_owner(&access_constructors[0].descriptor)
                    .expect("the access constructor descriptor has one object marker");
            assert_eq!(
                access_constructors[0].access_marker_owner.as_deref(),
                Some(marker_owner.as_slice())
            );
            assert!(
                source_report
                    .relations
                    .iter()
                    .any(|relation| relation.subclass_owner == marker_owner)
            );
            assert_eq!(first_shape.abstract_methods.is_empty(), class != "demo/Op");
            if class == "demo/Op" {
                assert_eq!(first_shape.abstract_methods.len(), 1);
                assert_eq!(first_shape.abstract_methods[0].name, b"apply");
                assert!(!first_shape.abstract_methods[0].has_code);
            }
            assert!(first_shape.implicit_members.iter().any(|member| {
                member.name == b"$VALUES" && member.access_flags == 0x101a && !member.has_code
            }));
            for member_name in [b"values".as_slice(), b"valueOf", b"$values", b"<clinit>"] {
                assert!(
                    first_shape
                        .implicit_members
                        .iter()
                        .any(|member| { member.name == member_name && member.has_code })
                );
            }
            assert!(
                source_report
                    .relations
                    .iter()
                    .all(|relation| relation.group_shape == *first_shape)
            );
        }
        assert!(
            serde_json::to_value(&source_report.report)
                .unwrap()
                .get("enum_constant_body_relations")
                .is_none()
        );
        let mut relation_tuples: Vec<_> = source_report
            .relations
            .iter()
            .map(|relation| {
                (
                    relation.field_index,
                    relation.allocation_bci,
                    relation.constructor_bci,
                    relation.subclass_owner.as_slice(),
                )
            })
            .collect();
        relation_tuples.sort_unstable();
        let expected_tuples: Vec<(u64, u32, u32, &[u8])> = match class {
            "demo/Op" => vec![(0, 0, 7, b"demo/Op$1"), (1, 13, 20, b"demo/Op$2")],
            "demo/Mixed" => vec![(0, 0, 7, b"demo/Mixed$1")],
            _ => Vec::new(),
        };
        assert_eq!(
            relation_tuples, expected_tuples,
            "relation mapping for {class}"
        );
        if expected > 0 {
            for relation in &source_report.relations {
                let bodies = relation.body_proof.as_ref().expect("child body proof ran");
                let methods = bodies
                    .as_ref()
                    .unwrap_or_else(|reason| panic!("{class}: {reason}"));
                assert_eq!(methods.len(), 1);
                assert_eq!(methods[0].item.identity.owner, relation.subclass);
                assert_eq!(
                    methods[0].item.name.raw().0,
                    if class == "demo/Op" {
                        b"apply".as_slice()
                    } else {
                        b"value".as_slice()
                    }
                );
                assert!(complete_enum_child_override(&methods[0]));
                let mut fallback = methods[0].clone();
                if let class_source::ClassSourceOutcome::Recovered { report, .. } =
                    &mut fallback.outcome
                {
                    report.quality = Quality::Fallback;
                    report.fallbacks.push("jre_test_fallback");
                }
                assert!(!complete_enum_child_override(&fallback));
                for guard in 0..7 {
                    let mut incomplete = methods[0].clone();
                    match guard {
                        0 => incomplete.declaration = None,
                        1 => incomplete.markers.push("jarde: test marker".to_owned()),
                        _ => {
                            let class_source::ClassSourceOutcome::Recovered { report, analysis } =
                                &mut incomplete.outcome
                            else {
                                unreachable!("the selected override was recovered")
                            };
                            match guard {
                                2 => {
                                    analysis.execution = ExecutionReport::Cancelled {
                                        usage: budget().usage(),
                                    };
                                }
                                3 => {
                                    report.execution = ExecutionReport::Cancelled {
                                        usage: budget().usage(),
                                    };
                                }
                                4 => report.representation = crate::ir::Representation::Mixed,
                                5 => report.syntax_status = crate::ir::SyntaxStatus::NotJava,
                                6 => report.content = RecoveryContent::ExplanationOnly,
                                _ => unreachable!(),
                            }
                        }
                    }
                    assert!(!complete_enum_child_override(&incomplete), "guard {guard}");
                }
            }
        }
        assert!(
            source_report
                .relations
                .iter()
                .all(|relation| { relation.constructor_descriptor == b"(Ljava/lang/String;I)V" })
        );
        let definitions: std::collections::HashSet<_> = source_report
            .relations
            .iter()
            .map(|relation| &relation.subclass)
            .collect();
        assert_eq!(
            definitions.len(),
            expected,
            "selected definitions for {class}"
        );
    }
    for class in ["Stage", "Measure"] {
        let complete = report(entries, class);
        assert!(matches!(
            complete.enum_constant_proof,
            crate::class_source::ClassSourceEnumConstantProof::Proved(_)
        ));
        assert!(complete.relations.is_empty());
        let mut limits = budget().limits().clone();
        limits.analysis_steps = complete.usage.analysis_steps;
        let bounded = report_with_budget(entries, class, Budget::new(limits));
        assert!(matches!(
            bounded.execution,
            ExecutionReport::Complete { .. }
        ));
        let mut bounded_usage = bounded.report.usage;
        bounded_usage.elapsed_millis = complete.usage.elapsed_millis;
        assert_eq!(bounded_usage, complete.usage, "budget usage for {class}");
        assert!(bounded.relations.is_empty());
    }
}

#[test]
fn proved_body_group_shares_selected_methods_and_their_physical_origins() {
    for debug in [true, false] {
        let entries = compiled_entries(debug);
        for (class, children) in [("demo/Op", 2), ("demo/Mixed", 1)] {
            let parent = report(&entries, class);
            let crate::class_source::ClassSourceEnumConstantProof::Proved(
                crate::class_source::ProvedEnumConstantGroup::Body(group),
            ) = &parent.enum_constant_proof
            else {
                panic!("the complete {class} body group must prove");
            };
            assert_eq!(group.constants.len(), 2);
            let main_code_count = parent
                .methods
                .iter()
                .filter(|method| {
                    matches!(
                        method.item.body,
                        crate::MemberBodyEvidence::CodeAttribute { .. }
                    )
                })
                .count() as u64;
            // Each selected child pays once for the typed constructor edge, once for its
            // constructor recovery, and once per retained override. Group assembly pays zero.
            let child_body_count: u64 = group
                .constants
                .iter()
                .filter_map(|item| {
                    item.methods
                        .as_ref()
                        .map(|methods| 2 + methods.len() as u64)
                })
                .sum();
            assert_eq!(
                parent.usage.method_bodies,
                main_code_count + child_body_count
            );
            assert_eq!(
                group
                    .constants
                    .iter()
                    .filter(|item| item.subclass.is_some())
                    .count(),
                children
            );
            let shape = &parent.relations[0].group_shape;
            let prefix = shape.initializer_prefix.as_ref().unwrap();
            for (position, item) in group.constants.iter().enumerate() {
                let candidate = &shape.constants[position];
                assert_eq!(item.field_index, candidate.field_index);
                assert_eq!(item.allocation_bci, candidate.allocation_bci);
                assert_eq!(item.constructor_bci, candidate.constructor_bci);
                assert_eq!(
                    item.field_write_bci,
                    prefix.constant_field_write_bcis[position]
                );
                let relation = parent
                    .relations
                    .iter()
                    .find(|relation| relation.field_index == item.field_index);
                match (&item.subclass, &item.methods, relation) {
                    (None, None, None) => {}
                    (Some(subclass), Some(methods), Some(relation)) => {
                        assert_eq!(subclass, &relation.subclass);
                        let retained = relation.body_proof.as_ref().unwrap().as_ref().unwrap();
                        assert!(std::sync::Arc::ptr_eq(methods, retained));
                        assert_eq!(methods.len(), 1);
                        for method in methods.iter() {
                            assert_eq!(method.item.identity.owner, *subclass);
                            let class_source::ClassSourceOutcome::Recovered { report, .. } =
                                &method.outcome
                            else {
                                panic!("the selected override must retain its recovered Code");
                            };
                            assert!(report.source_map.segments().iter().any(|segment| {
                                segment.origin().primary().method() == Some(&method.item.identity)
                            }));
                        }
                    }
                    other => panic!("proved constant and relation disagree: {other:?}"),
                }
            }
        }
    }
}

#[test]
fn enum_body_projection_is_atomic_when_the_second_body_cannot_be_written() {
    let entries = compiled_entries(false);
    let parent = report(&entries, "demo/Op");
    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(mut group),
    ) = parent.enum_constant_proof.clone()
    else {
        panic!("the source must have a proved body group");
    };
    let shape = &parent.relations[0].group_shape;
    let second = group.constants[1].methods.as_ref().unwrap();
    let mut broken = second.to_vec();
    broken[0].text = "incomplete method".to_owned();
    group.constants[1].methods = Some(broken.into());
    assert!(
        class_source::prepare_enum_constant_body_source_projection(
            parent.declaration.as_ref().unwrap(),
            &parent.fields,
            &parent.methods,
            &parent.enum_constructor_signatures,
            &group,
            shape,
            &mut budget(),
        )
        .unwrap()
        .is_none()
    );
    let physical = class_source::source_text(
        parent.declaration.as_ref().unwrap(),
        &parent.fields,
        &parent.methods,
        &class_source::ClassSourceTextContext {
            source_target: crate::SourceTarget::JAVA_8,
            initializer_field_order: None,
            declared_methods: parent.methods.len() as u64,
            member_table: None,
            execution: &parent.execution,
            enum_projection: None,
            array_helper_indices: None,
            member_texts: None,
            array_helper_markers: None,
            hidden_fields: None,
        },
    )
    .text;
    assert!(!physical.contains("ADD {"));
    assert!(!physical.contains("MULTIPLY {"));
    assert!(!physical.contains("selected enum child definition"));
    assert!(physical.contains(parent.fields[0].declaration.as_ref().unwrap()));
    assert!(physical.contains(parent.fields[1].declaration.as_ref().unwrap()));
    assert!(
        physical.contains(
            &parent
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == b"<init>")
                .unwrap()
                .text
        )
    );
    // The first body was already staged locally when the second failed. No caller-visible
    // projection exists, and neither the parent members nor the child Code was rewritten.
    assert!(parent.text.contains("ADD {"));
    assert!(parent.text.contains("MULTIPLY {"));
    assert!(
        parent
            .fields
            .iter()
            .any(|field| field.item.name.raw().0 == b"ADD")
    );
    assert!(
        parent
            .methods
            .iter()
            .any(|method| method.item.name.raw().0 == b"<init>")
    );
    for relation in &parent.relations {
        let child = relation.body_proof.as_ref().unwrap().as_ref().unwrap();
        assert!(matches!(
            child[0].outcome,
            class_source::ClassSourceOutcome::Recovered { .. }
        ));
    }
}

#[test]
fn enum_body_projection_keeps_physical_json_and_independent_child_requests() {
    for debug in [true, false] {
        let entries = compiled_entries(debug);
        let parent = report(&entries, "demo/Op");
        let crate::class_source::ClassSourceEnumConstantProof::Proved(
            crate::class_source::ProvedEnumConstantGroup::Body(group),
        ) = &parent.enum_constant_proof
        else {
            panic!("the source must have a proved body group");
        };
        let json = serde_json::to_value(&parent.report).unwrap();
        assert_eq!(
            json["fields"].as_array().unwrap().len(),
            parent.fields.len()
        );
        assert_eq!(
            json["methods"].as_array().unwrap().len(),
            parent.methods.len()
        );
        for constant in &group.constants {
            let field = &parent.fields[constant.field_index as usize];
            assert_eq!(
                json["fields"][constant.field_index as usize]["item"]["identity"],
                serde_json::to_value(&field.item.identity).unwrap()
            );
            let child_id = constant.subclass.as_ref().unwrap();
            assert!(parent.text.contains(&format!(
                "// jarde: selected enum child definition: {child_id:?}"
            )));
            let method = &constant.methods.as_ref().unwrap()[0];
            let child = report(
                &entries,
                if constant.field_index == group.constants[0].field_index {
                    "demo/Op$1"
                } else {
                    "demo/Op$2"
                },
            );
            assert_eq!(&child.class, child_id);
            let independent = child
                .methods
                .iter()
                .find(|item| item.item.identity == method.item.identity)
                .unwrap();
            let class_source::ClassSourceOutcome::Recovered {
                report: child_code, ..
            } = &independent.outcome
            else {
                panic!("the independent child class source retains Code");
            };
            let class_source::ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
                panic!("the selected child method has Code");
            };
            assert_eq!(child_code.text, report.text);
            let method_json = serde_json::to_value(method).unwrap();
            assert_eq!(
                method_json["item"]["identity"],
                serde_json::to_value(&method.item.identity).unwrap()
            );
            assert_eq!(
                method_json["outcome"]["report"]["source_map"],
                serde_json::to_value(&report.source_map).unwrap()
            );
            assert!(!report.source_map.segments().is_empty());

            let engine = Engine::new();
            let mut method_budget = budget();
            let snapshot = engine
                .open(ArtifactInput::bytes(jar(&entries)), &mut method_budget)
                .unwrap();
            let request = MethodOperationRequest {
                method: MethodRef::Method {
                    method: method.item.identity.clone(),
                },
                environment: EnvironmentRequest {
                    snapshot: snapshot.id().clone(),
                    scope: PhysicalScope::SnapshotAll,
                    policy: EnvironmentPolicy::PlainJar,
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    loader: jarde_reader::view::LoaderId("app".to_owned()),
                },
            };
            let OperationOutcome::Performed(only) = engine
                .recover_target_with_evidence(
                    std::slice::from_ref(&snapshot),
                    crate::SourceTarget::JAVA_8,
                    &request,
                    &RecoveryEvidenceRequest::all(),
                    &mut method_budget,
                )
                .unwrap()
            else {
                panic!("the selected child method must remain independently recoverable");
            };
            assert_eq!(only.method, method.item.identity);
            assert_eq!(only.recovered.recovery().text, report.text);
            assert_eq!(only.recovered.recovery().source_map, report.source_map);
        }
    }
}

#[test]
fn enum_body_projection_budget_and_cancellation_leave_no_half_body() {
    let entries = compiled_entries(false);
    let complete = report(&entries, "demo/Op");
    for dimension in ["output", "read", "ir"] {
        let total = match dimension {
            "output" => complete.usage.output_bytes,
            "read" => complete.usage.read_bytes,
            "ir" => complete.usage.ir_items,
            _ => unreachable!(),
        };
        // The strict call-winner proof reads its assignability evidence inside the same
        // run, so the enum proof's own stop boundary sits some bytes below the run total;
        // walk down to it instead of pinning an exact cross-run accounting.
        let mut stopped = None;
        let boundary_steps = [
            1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192,
        ];
        'search: for below in boundary_steps {
            let mut limits = budget().limits().clone();
            match dimension {
                "output" => limits.output_bytes = total - below,
                "read" => limits.read_bytes = total - below,
                "ir" => limits.ir_items = total - below,
                _ => unreachable!(),
            }
            let candidate = report_with_budget(&entries, "demo/Op", Budget::new(limits));
            if matches!(
                candidate.enum_constant_proof,
                crate::class_source::ClassSourceEnumConstantProof::Stopped { .. }
            ) {
                stopped = Some((below, candidate));
                break 'search;
            }
        }
        let (below, stopped) =
            stopped.expect("the enum proof has a budget stop boundary below the run total");
        println!("{dimension}: boundary at total-{below}");
        assert!(!stopped.text.contains("ADD {"), "{dimension}");
        assert!(!stopped.text.contains("MULTIPLY {"), "{dimension}");
        assert!(
            !stopped.text.contains("selected enum child definition"),
            "{dimension}"
        );
        if dimension == "output" {
            assert_eq!(stopped.fields, complete.fields);
            assert_eq!(stopped.methods.len(), complete.methods.len());
            for (left, right) in stopped.methods.iter().zip(&complete.methods) {
                assert_eq!(left.item, right.item);
                assert_eq!(left.text, right.text);
            }
        }
    }

    let crate::class_source::ClassSourceEnumConstantProof::Proved(
        crate::class_source::ProvedEnumConstantGroup::Body(group),
    ) = &complete.enum_constant_proof
    else {
        panic!("the complete input has a proved group");
    };
    let cancellation = jarde_reader::budget::CancellationToken::new();
    let mut cancelled =
        Budget::with_cancellation_token(budget().limits().clone(), cancellation.clone());
    cancellation.cancel();
    assert!(matches!(
        class_source::prepare_enum_constant_body_source_projection(
            complete.declaration.as_ref().unwrap(),
            &complete.fields,
            &complete.methods,
            &complete.enum_constructor_signatures,
            group,
            &complete.relations[0].group_shape,
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
}

#[test]
fn enum_constant_body_relations_follow_each_verified_construction_and_reject_missing_or_changed_rows()
 {
    let entries = compiled_entries(true);
    assert_positive(&entries, true);
    let op_first = b"demo/Op$1.class".to_vec();
    let mut missing = entries.clone();
    missing.retain(|(name, _)| name != &op_first);
    let missing_report = report(&missing, "demo/Op");
    assert_eq!(missing_report.relations.len(), 1);
    assert!(!missing_report.text.contains("ADD {"));

    let mut ambiguous = entries.clone();
    let duplicate = ambiguous
        .iter()
        .find(|(name, _)| name == &op_first)
        .unwrap()
        .clone();
    ambiguous.push(duplicate);
    let ambiguous_report = report(&ambiguous, "demo/Op");
    assert_eq!(ambiguous_report.relations.len(), 1);
    assert!(!ambiguous_report.text.contains("ADD {"));

    let mut changed = entries.clone();
    let child = changed
        .iter_mut()
        .find(|(name, _)| name == &op_first)
        .unwrap();
    child.1 = mutate_anonymous_outer_index(&child.1, b"demo/Op$1", b"demo/Op");
    let changed_report = report(&changed, "demo/Op");
    assert_eq!(changed_report.relations.len(), 1);
    assert!(!changed_report.text.contains("ADD {"));

    let mut incomplete_member = entries.clone();
    let op = incomplete_member
        .iter_mut()
        .find(|(name, _)| name == b"demo/Op.class")
        .unwrap();
    op.1 = mutate_method_flags(&op.1, b"$values", b"()[Ldemo/Op;", 0x1000);
    let incomplete_report = report(&incomplete_member, "demo/Op");
    assert!(incomplete_report.relations.is_empty());
    assert!(matches!(
        incomplete_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));

    let mut wrong_owner = entries.clone();
    let op = wrong_owner
        .iter_mut()
        .find(|(name, _)| name == b"demo/Op.class")
        .unwrap();
    op.1 = mutate_initializer_constructor_owner(&op.1, 7, b"demo/Op");
    let wrong_owner_report = report(&wrong_owner, "demo/Op");
    assert!(wrong_owner_report.relations.is_empty());
    assert!(matches!(
        wrong_owner_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Stopped { .. }
    ));

    let mut limits = budget().limits().clone();
    // The report now performs a separately charged nested-member census after enum proof;
    // total report usage minus one no longer isolates the enum proof's own stop boundary.
    // Exhaust analysis before proof begins so this assertion remains about enum proof state.
    limits.analysis_steps = 0;
    let bounded = report_with_budget(&entries, "demo/Op", Budget::new(limits));
    assert!(!matches!(
        bounded.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Proved(_)
    ));
    assert!(matches!(
        bounded.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Stopped { .. }
    ));

    assert_positive(&compiled_entries(false), false);
}

#[test]
fn enum_body_group_requires_each_abstract_implementation_and_keeps_physical_child() {
    for debug in [true, false] {
        let mut entries = compiled_entries(debug);
        let child = entries
            .iter_mut()
            .find(|(name, _)| name == b"demo/Op$2.class")
            .unwrap();
        child.1 = rename_single_utf8(&child.1, b"apply", b"aplly");
        let parent = report(&entries, "demo/Op");
        assert!(matches!(
            parent.enum_constant_proof,
            crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
        ));
        assert_eq!(parent.relations.len(), 2);
        assert!(matches!(&parent.relations[1].body_proof,
            Some(Err(reason)) if reason.contains("base declaration")));
        assert!(
            parent
                .methods
                .iter()
                .any(|method| method.item.name.raw().0 == b"apply"
                    && matches!(method.outcome, class_source::ClassSourceOutcome::NoBody))
        );
        let child = report(&entries, "demo/Op$2");
        assert!(
            child
                .methods
                .iter()
                .any(|method| method.item.name.raw().0 == b"aplly"
                    && matches!(
                        method.outcome,
                        class_source::ClassSourceOutcome::Recovered { .. }
                    ))
        );
    }
}

#[test]
fn enum_body_group_rejects_a_changed_generated_values_helper() {
    for debug in [true, false] {
        let mut entries = compiled_entries(debug);
        let main = entries
            .iter_mut()
            .find(|(name, _)| name == b"demo/Op.class")
            .unwrap();
        main.1 = rename_single_utf8(&main.1, b"clone", b"cloen");
        let parent = report(&entries, "demo/Op");
        assert!(matches!(&parent.enum_constant_proof,
            crate::class_source::ClassSourceEnumConstantProof::Refused { reason }
                if reason.contains("generated enum API")));
        assert_eq!(parent.relations.len(), 2);
        assert!(parent.relations.iter().all(|relation| {
            relation.use_census.exclusive
                && matches!(&relation.body_proof, Some(Ok(methods)) if methods.len() == 1)
        }));
        assert!(
            parent
                .methods
                .iter()
                .any(|method| method.item.name.raw().0 == b"values")
        );
    }
}

#[test]
fn enum_child_body_proof_rejects_fields_effects_and_unspellable_overrides() {
    const FIELD: &str = "package demo; public enum Op { ADD { int capture; public int apply(int a, int b) { return a + b; } }, MULTIPLY { public int apply(int a, int b) { return a * b; } }; public abstract int apply(int a, int b); }";
    let field = compiled_entries_with_op(false, FIELD);
    let field_report = report(&field, "demo/Op");
    let first = field_report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$1")
        .unwrap();
    assert!(first.use_census.exclusive);
    assert!(matches!(&first.body_proof, Some(Err(reason)) if reason.contains("field")));
    assert!(matches!(
        field_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));

    const EFFECT: &str = "package demo; public enum Op { ADD { { System.nanoTime(); } public int apply(int a, int b) { return a + b; } }, MULTIPLY { public int apply(int a, int b) { return a * b; } }; public abstract int apply(int a, int b); }";
    let effect = compiled_entries_with_op(false, EFFECT);
    let effect_report = report(&effect, "demo/Op");
    let first = effect_report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$1")
        .unwrap();
    assert!(first.constructor_bridge.is_err());
    assert!(first.body_proof.is_none());
    assert!(matches!(
        effect_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));

    let mut illegal = compiled_entries(false);
    let child = illegal
        .iter_mut()
        .find(|(name, _)| name == b"demo/Op$1.class")
        .unwrap();
    child.1 = mutate_method_flags(&child.1, b"apply", b"(II)I", 0x0001);
    let illegal_report = report(&illegal, "demo/Op");
    let first = illegal_report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$1")
        .unwrap();
    assert!(matches!(&first.body_proof, Some(Err(reason)) if reason.contains("override")));
    assert!(matches!(
        illegal_report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
}

#[test]
fn enum_child_exceptional_body_cannot_pass_full_recovery() {
    const EXCEPTIONAL: &str = "package demo; public enum Op { ADD { public int apply(int a, int b) { try { return a + b; } catch (RuntimeException e) { return -1; } } }, MULTIPLY { public int apply(int a, int b) { return a * b; } }; public abstract int apply(int a, int b); }";
    let entries = compiled_entries_with_op(false, EXCEPTIONAL);
    let report = report(&entries, "demo/Op");
    let first = report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$1")
        .unwrap();
    assert!(
        matches!(&first.body_proof, Some(Err(_))),
        "{:#?}",
        first.body_proof
    );
    assert!(matches!(
        report.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Refused { .. }
    ));
}

#[test]
fn enum_child_body_recovery_is_evidence_independent_and_budgeted() {
    let entries = compiled_entries(false);
    let engine = Engine::new();
    let mut all_budget = budget();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar(&entries)), &mut all_budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("demo/Op"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: jarde_reader::view::LoaderId("app".to_owned()),
        },
    };
    let mut essential_budget = budget();
    let (essential, essential_relations, _) =
        enum_body_relation_observation::observe(&request, |request| {
            let OperationOutcome::Performed(essential) = engine
                .class_source_with_evidence(
                    std::slice::from_ref(&snapshot),
                    request,
                    &RecoveryEvidenceRequest::essential(),
                    &mut essential_budget,
                )
                .unwrap()
            else {
                panic!("the selected enum is unique");
            };
            essential
        });
    assert!(essential_relations.iter().all(|relation| {
        matches!(&relation.body_proof, Some(Ok(methods)) if methods.len() == 1)
    }));
    let (all, all_relations, _) = enum_body_relation_observation::observe(&request, |request| {
        let OperationOutcome::Performed(all) = engine
            .class_source_with_evidence(
                std::slice::from_ref(&snapshot),
                request,
                &RecoveryEvidenceRequest::all(),
                &mut all_budget,
            )
            .unwrap()
        else {
            panic!("the selected enum is unique")
        };
        all
    });
    assert_eq!(all.text, essential.text);
    assert!(all.text.contains("selected enum child definition"));
    for (left, right) in essential_relations.iter().zip(&all_relations) {
        assert_eq!(left.subclass, right.subclass);
        let left = left.body_proof.as_ref().unwrap().as_ref().unwrap();
        let right = right.body_proof.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(left[0].item.identity, right[0].item.identity);
        assert_eq!(left[0].text, right[0].text);
        let (
            class_source::ClassSourceOutcome::Recovered { report: left, .. },
            class_source::ClassSourceOutcome::Recovered { report: right, .. },
        ) = (&left[0].outcome, &right[0].outcome)
        else {
            panic!("same-run child bodies remain recovered");
        };
        assert!(left.projection_has_own_origin() && right.projection_has_own_origin());
        assert!(
            left.source_map.is_empty(),
            "essential publishes no optional child SourceMap"
        );
        assert!(
            !right.source_map.is_empty(),
            "all preserves the requested child SourceMap"
        );
    }
    let mut limits = budget().limits().clone();
    limits.method_bodies = essential.usage.method_bodies.saturating_sub(1);
    let bounded = report_with_budget(&entries, "demo/Op", Budget::new(limits));
    assert!(matches!(
        bounded.enum_constant_proof,
        crate::class_source::ClassSourceEnumConstantProof::Stopped { .. }
    ));
    assert!(!bounded.text.contains("ADD {"));

    let mut read_budget = budget();
    let op_bytes = &entries
        .iter()
        .find(|(name, _)| name == b"demo/Op.class")
        .unwrap()
        .1;
    let op_facts = class_member_facts(op_bytes, &mut read_budget).unwrap();
    let cancellation = jarde_reader::budget::CancellationToken::new();
    let mut cancelled =
        Budget::with_cancellation_token(budget().limits().clone(), cancellation.clone());
    cancellation.cancel();
    let result = prove_enum_constant_child_body(
        EnumChildBodyTestEnv {
            engine: &engine,
            content: std::slice::from_ref(&snapshot),
            request: &request,
            ctx: ClassSourceContext::DIRECT,
        },
        &essential_relations[0],
        &op_facts.methods,
        &RecoveryEvidenceRequest::essential(),
        &mut cancelled,
    );
    assert!(matches!(
        result,
        Err(Error::Cancelled { .. }) | Ok((Err(_), ExecutionReport::Cancelled { .. }))
    ));
}

#[test]
fn enum_constant_body_census_rejects_another_constant_and_other_class_code_use() {
    let entries = compiled_entries(true);
    let mut reused = entries.clone();
    let op = &mut reused
        .iter_mut()
        .find(|(name, _)| name == b"demo/Op.class")
        .unwrap()
        .1;
    *op = mutate_initializer_new_owner(op, 13, b"demo/Op$1");
    *op = mutate_initializer_constructor_owner(op, 20, b"demo/Op$1");
    let reused_report = report(&reused, "demo/Op");
    assert_eq!(reused_report.relations.len(), 2);
    assert!(
        reused_report
            .relations
            .iter()
            .all(|relation| !relation.use_census.exclusive)
    );

    let mut other_code = entries;
    let child = &mut other_code
        .iter_mut()
        .find(|(name, _)| name == b"demo/Op$2.class")
        .unwrap()
        .1;
    *child = mutate_child_super_call_owner(child, b"demo/Op$1");
    let other_report = report(&other_code, "demo/Op");
    let first = other_report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$1")
        .expect("the selected child relation survives a change to its Code");
    let changed_child = other_report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$2")
        .unwrap();
    assert!(changed_child.constructor_bridge.is_err());
    assert!(!first.use_census.exclusive);
    assert!(first.use_census.scans[0].hits.iter().any(|item| {
        matches!(&item.location, Location::Code { method, .. }
            if method.owner != first.subclass && method.owner != other_report.class)
            && item.operation == jarde_java::port::CensusOperation::InvokeSpecial
    }));

    let mut changed_sibling = compiled_entries(false);
    let sibling = &mut changed_sibling
        .iter_mut()
        .find(|(name, _)| name == b"demo/Op$2.class")
        .unwrap()
        .1;
    *sibling = mutate_anonymous_outer_index(sibling, b"demo/Op$1", b"demo/Op");
    let changed_report = report(&changed_sibling, "demo/Op");
    let first = changed_report
        .relations
        .iter()
        .find(|relation| relation.subclass_owner == b"demo/Op$1")
        .unwrap();
    assert!(!first.use_census.exclusive);
    assert!(first.use_census.scans[0].hits.iter().any(|item| {
        item.operation == jarde_java::port::CensusOperation::InnerClass
            && matches!(&item.location, Location::ClassOffset { definition, .. }
                if definition != &first.subclass && definition != &changed_report.class)
    }));
}

#[test]
fn enum_constructor_edges_require_exact_forwarding_and_targets() {
    const BASE: &[u8] = b"(Ljava/lang/String;I)V";
    const ACCESS: &[u8] = b"(Ljava/lang/String;ILdemo/Op$1;)V";
    for debug in [true, false] {
        let entries = compiled_entries(debug);
        let good = report(&entries, "demo/Op");
        assert_eq!(good.relations.len(), 2);
        assert!(good.relations.iter().all(|relation| {
            relation.group_shape.constructor_chain.is_ok() && relation.constructor_bridge.is_ok()
        }));

        let plain = entries
            .iter()
            .find(|(name, _)| name == b"demo/Plain.class")
            .unwrap();
        let plain_report = report(&entries, "demo/Plain");
        assert!(plain_report.relations.is_empty());
        let prove_plain = |bytes: &[u8]| {
            let mut read_budget = budget();
            let facts = class_member_facts(bytes, &mut read_budget).unwrap();
            let pool = class_constant_pool(bytes, &read_budget).unwrap();
            let header = facts
                .methods
                .iter()
                .find(|method| {
                    method.name.raw().0 == b"<init>" && method.descriptor.raw().0 == BASE
                })
                .unwrap();
            prove_enum_physical_constructor(
                bytes,
                header,
                member_identity(&plain_report.class, header),
                &pool,
                EnumConstructorTarget {
                    enum_owner: b"java/lang/Enum",
                    access_descriptor: BASE,
                    parameters: &[],
                    marker: false,
                },
                &mut read_budget,
            )
            .unwrap()
        };
        let direct = prove_plain(&plain.1).unwrap();
        assert_eq!(direct.call_bci, 3);
        assert_eq!(direct.target_owner, b"java/lang/Enum");
        assert!(prove_plain(&mutate_constructor_byte(&plain.1, BASE, 2, 0x04)).is_err());
        assert!(
            prove_plain(&mutate_constructor_call_target(
                &plain.1,
                BASE,
                3,
                b"demo/Plain",
            ))
            .is_err()
        );

        let mixed = report(&entries, "demo/Mixed");
        assert_eq!(mixed.relations.len(), 1);
        assert_eq!(
            mixed.relations[0].group_shape.direct_constant_bcis,
            Ok(vec![20]),
        );
        let mut changed_mixed_constructor = entries.clone();
        let mixed_bytes = &mut changed_mixed_constructor
            .iter_mut()
            .find(|(name, _)| name == b"demo/Mixed.class")
            .unwrap()
            .1;
        *mixed_bytes = mutate_constructor_byte(mixed_bytes, BASE, 2, 0x04);
        let changed_mixed_report = report(&changed_mixed_constructor, "demo/Mixed");
        assert_eq!(changed_mixed_report.relations.len(), 1);
        assert!(
            changed_mixed_report.relations[0]
                .group_shape
                .constructor_chain
                .is_err()
        );
        assert!(
            changed_mixed_report.relations[0]
                .group_shape
                .direct_constant_bcis
                .is_err()
        );

        // BCI 20 is the ordinary constant's invokespecial in Mixed's physical <clinit>.
        // It must call Mixed.<init>, even though the first constant uses Mixed$1.
        let mut changed_mixed_target = entries.clone();
        let mixed_bytes = &mut changed_mixed_target
            .iter_mut()
            .find(|(name, _)| name == b"demo/Mixed.class")
            .unwrap()
            .1;
        *mixed_bytes = mutate_initializer_constructor_owner(mixed_bytes, 20, b"demo/Mixed$1");
        let changed_mixed_target_report = report(&changed_mixed_target, "demo/Mixed");
        assert!(changed_mixed_target_report.relations.is_empty());

        for (bci, opcode) in [(2, 0x04), (0, 0x2d), (6, 0xbf)] {
            let mut changed = entries.clone();
            let op = &mut changed
                .iter_mut()
                .find(|(name, _)| name == b"demo/Op.class")
                .unwrap()
                .1;
            *op = mutate_constructor_byte(op, ACCESS, bci, opcode);
            let changed_report = report(&changed, "demo/Op");
            assert!(
                changed_report
                    .relations
                    .iter()
                    .all(|relation| { relation.group_shape.constructor_chain.is_err() }),
                "bridge edit at {bci}, debug={debug}"
            );
        }

        let mut changed_target = entries.clone();
        let op = &mut changed_target
            .iter_mut()
            .find(|(name, _)| name == b"demo/Op.class")
            .unwrap()
            .1;
        *op = mutate_constructor_call_target(op, ACCESS, 3, b"java/lang/Enum");
        let target_report = report(&changed_target, "demo/Op");
        assert!(
            target_report
                .relations
                .iter()
                .all(|relation| { relation.group_shape.constructor_chain.is_err() }),
            "wrong bridge target, debug={debug}"
        );

        let mut changed_child = entries.clone();
        let child = &mut changed_child
            .iter_mut()
            .find(|(name, _)| name == b"demo/Op$1.class")
            .unwrap()
            .1;
        *child = mutate_constructor_byte(child, BASE, 3, 0x2c);
        let child_report = report(&changed_child, "demo/Op");
        let first = child_report
            .relations
            .iter()
            .find(|relation| relation.subclass_owner == b"demo/Op$1")
            .unwrap();
        assert!(
            first.constructor_bridge.is_err(),
            "non-null marker, debug={debug}"
        );

        let op = entries
            .iter()
            .find(|(name, _)| name == b"demo/Op.class")
            .unwrap();
        let mutated_private = mutate_constructor_byte(&op.1, BASE, 2, 0x04);
        let mut changed_private = entries.clone();
        changed_private
            .iter_mut()
            .find(|(name, _)| name == b"demo/Op.class")
            .unwrap()
            .1 = mutated_private;
        let private_report = report(&changed_private, "demo/Op");
        assert!(
            private_report
                .relations
                .iter()
                .all(|relation| { relation.group_shape.constructor_chain.is_err() }),
            "private constructor changed ordinal, debug={debug}"
        );
    }
}

#[test]
fn enum_child_constructor_read_preserves_budget_and_cancellation_stops() {
    let entries = compiled_entries(false);
    let child = entries
        .iter()
        .find(|(name, _)| name == b"demo/Op$1.class")
        .unwrap();
    let selected = report(&entries, "demo/Op").relations[0].subclass.clone();
    let mut read_budget = budget();
    let facts = class_member_facts(&child.1, &mut read_budget).unwrap();
    let pool = class_constant_pool(&child.1, &read_budget).unwrap();
    let header = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>")
        .unwrap();
    let identity = member_identity(&selected, header);
    let mut limits = budget().limits().clone();
    limits.code_bytes = 3;
    let mut bounded = Budget::new(limits);
    assert!(matches!(
        prove_enum_physical_constructor(
            &child.1,
            header,
            identity.clone(),
            &pool,
            EnumConstructorTarget {
                enum_owner: b"demo/Op",
                access_descriptor: b"(Ljava/lang/String;ILdemo/Op$1;)V",
                parameters: &[],
                marker: true,
            },
            &mut bounded,
        ),
        Err(Error::BudgetExceeded { .. })
    ));
    let cancellation = jarde_reader::budget::CancellationToken::new();
    let mut cancelled =
        Budget::with_cancellation_token(budget().limits().clone(), cancellation.clone());
    cancellation.cancel();
    assert!(matches!(
        prove_enum_physical_constructor(
            &child.1,
            header,
            identity,
            &pool,
            EnumConstructorTarget {
                enum_owner: b"demo/Op",
                access_descriptor: b"(Ljava/lang/String;ILdemo/Op$1;)V",
                parameters: &[],
                marker: true,
            },
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
}

#[test]
fn enum_body_prefix_reads_actual_name_and_ordinal_and_allows_closed_user_suffix() {
    for debug in [true, false] {
        let entries = compiled_entries(debug);
        for (bci, byte, expected) in [(4, None, "name"), (6, Some(0x04), "ordinal")] {
            let mut changed = entries.clone();
            let op = &mut changed
                .iter_mut()
                .find(|(name, _)| name == b"demo/Op.class")
                .unwrap()
                .1;
            *op = if let Some(opcode) = byte {
                mutate_initializer_byte(op, bci, opcode)
            } else {
                mutate_initializer_name_argument(op, bci, b"MULTIPLY")
            };
            let changed_report = report(&changed, "demo/Op");
            assert_eq!(changed_report.relations.len(), 2);
            assert!(
                changed_report
                    .relations
                    .iter()
                    .all(|relation| relation.group_shape.initializer_prefix.is_err()),
                "equal-width {expected} edit, debug={debug}"
            );
            assert!(!matches!(
                changed_report.enum_constant_proof,
                crate::class_source::ClassSourceEnumConstantProof::Proved(_)
            ));
        }

        let mut changed_factory = entries.clone();
        let op = &mut changed_factory
            .iter_mut()
            .find(|(name, _)| name == b"demo/Op.class")
            .unwrap()
            .1;
        *op = mutate_values_factory_field(op, 6, b"MULTIPLY");
        let changed_report = report(&changed_factory, "demo/Op");
        assert_eq!(changed_report.relations.len(), 2);
        assert!(
            changed_report
                .relations
                .iter()
                .all(|relation| relation.group_shape.initializer_prefix.is_err()),
            "equal-width $values() element edit, debug={debug}"
        );

        let source = OP.replace(
            "    public abstract int apply",
            "    static int initialized; static { initialized = 5; }\n    public abstract int apply",
        );
        let with_suffix = compiled_entries_with_op(debug, &source);
        let suffix_report = report(&with_suffix, "demo/Op");
        assert_eq!(suffix_report.relations.len(), 2);
        assert!(
            suffix_report
                .relations
                .iter()
                .all(|relation| relation.group_shape.initializer_prefix.is_ok()),
            "closed user static suffix, debug={debug}"
        );
    }
}

#[test]
fn enum_body_prefix_rejects_extra_alias_store_and_unclosed_suffix() {
    use jarde_java::class_unit::channels::enum_unit::{
        EnumCodeInstruction, EnumCodeReference, EnumMethodCodeCandidate,
    };

    let entries = compiled_entries(true);
    let shape = report(&entries, "demo/Op").relations[0].group_shape.clone();
    let owner = b"demo/Op";
    let descriptor = b"Ldemo/Op;".to_vec();
    let instruction = |bci, width, opcode, reference| EnumCodeInstruction {
        bci,
        width,
        opcode,
        immediate: None,
        local: None,
        increment: None,
        interface_count: None,
        reference,
        branch_target_bci: None,
    };
    let mut instructions = Vec::new();
    for constant in &shape.constants {
        let bci = constant.allocation_bci;
        instructions.extend([
            instruction(
                bci,
                3,
                0xbb,
                Some(EnumCodeReference::Class(constant.allocation_owner.clone())),
            ),
            instruction(bci + 3, 1, 0x59, None),
            instruction(
                bci + 4,
                2,
                0x12,
                Some(EnumCodeReference::String(constant.field_name.clone())),
            ),
            instruction(bci + 6, 1, 0x03 + constant.expected_ordinal as u8, None),
            instruction(
                bci + 7,
                3,
                0xb7,
                Some(EnumCodeReference::Method {
                    owner: constant.constructor_owner.clone(),
                    name: b"<init>".to_vec(),
                    descriptor: constant.constructor_descriptor.clone(),
                    interface: false,
                }),
            ),
            instruction(
                bci + 10,
                3,
                0xb3,
                Some(EnumCodeReference::Field {
                    owner: owner.to_vec(),
                    name: constant.field_name.clone(),
                    descriptor: descriptor.clone(),
                }),
            ),
        ]);
    }
    instructions.extend([
        instruction(
            26,
            3,
            0xb8,
            Some(EnumCodeReference::Method {
                owner: owner.to_vec(),
                name: b"$values".to_vec(),
                descriptor: b"()[Ldemo/Op;".to_vec(),
                interface: false,
            }),
        ),
        instruction(
            29,
            3,
            0xb3,
            Some(EnumCodeReference::Field {
                owner: owner.to_vec(),
                name: b"$VALUES".to_vec(),
                descriptor: b"[Ldemo/Op;".to_vec(),
            }),
        ),
        instruction(32, 1, 0xb1, None),
    ]);
    let code = EnumMethodCodeCandidate {
        table_index: 0,
        member: None,
        complete: true,
        exception_handler_count: 0,
        instructions,
        member_uses: Vec::new(),
    };
    let mut factory_instructions = vec![
        instruction(0, 1, 0x05, None),
        instruction(1, 3, 0xbd, Some(EnumCodeReference::Class(owner.to_vec()))),
    ];
    for (ordinal, constant) in shape.constants.iter().enumerate() {
        let start = 4 + ordinal as u32 * 6;
        factory_instructions.extend([
            instruction(start, 1, 0x59, None),
            instruction(start + 1, 1, 0x03 + ordinal as u8, None),
            instruction(
                start + 2,
                3,
                0xb2,
                Some(EnumCodeReference::Field {
                    owner: owner.to_vec(),
                    name: constant.field_name.clone(),
                    descriptor: descriptor.clone(),
                }),
            ),
            instruction(start + 5, 1, 0x53, None),
        ]);
    }
    factory_instructions.push(instruction(16, 1, 0xb0, None));
    let factory = EnumMethodCodeCandidate {
        table_index: shape.implicit_members[4].table_index,
        member: None,
        complete: true,
        exception_handler_count: 0,
        instructions: factory_instructions,
        member_uses: Vec::new(),
    };
    let prove = |code: &EnumMethodCodeCandidate| {
        prove_enum_body_initializer_prefix(
            code,
            Some(&factory),
            owner,
            &shape.constants,
            &shape.implicit_members[0],
        )
    };
    assert!(prove(&code).is_ok());
    assert!(
        prove_enum_body_initializer_prefix(
            &code,
            None,
            owner,
            &shape.constants,
            &shape.implicit_members[0],
        )
        .is_err()
    );
    let mut incomplete = code.clone();
    incomplete.complete = false;
    assert!(prove(&incomplete).is_err());

    let mut aliased = code.clone();
    aliased
        .instructions
        .insert(5, instruction(10, 1, 0x59, None));
    aliased
        .instructions
        .insert(6, instruction(11, 1, 0x4b, None));
    for later in &mut aliased.instructions[7..] {
        later.bci += 2;
    }
    assert!(
        prove(&aliased).is_err(),
        "dup/astore must not retain the object"
    );

    let mut extra_store = code.clone();
    extra_store
        .instructions
        .insert(5, instruction(10, 1, 0x59, None));
    extra_store.instructions.insert(
        6,
        instruction(
            11,
            3,
            0xb3,
            Some(EnumCodeReference::Field {
                owner: owner.to_vec(),
                name: b"extra".to_vec(),
                descriptor: descriptor.clone(),
            }),
        ),
    );
    for later in &mut extra_store.instructions[7..] {
        later.bci += 4;
    }
    assert!(
        prove(&extra_store).is_err(),
        "dup/putstatic must not add a store"
    );

    let mut unfinished = code.clone();
    unfinished.instructions.pop();
    assert!(prove(&unfinished).is_err());

    let mut suffix_alias = code.clone();
    suffix_alias.instructions.pop();
    suffix_alias.instructions.extend([
        instruction(
            32,
            3,
            0xb2,
            Some(EnumCodeReference::Field {
                owner: owner.to_vec(),
                name: b"ADD".to_vec(),
                descriptor: descriptor.clone(),
            }),
        ),
        instruction(
            35,
            3,
            0xb3,
            Some(EnumCodeReference::Field {
                owner: owner.to_vec(),
                name: b"alias".to_vec(),
                descriptor,
            }),
        ),
        instruction(38, 1, 0xb1, None),
    ]);
    assert!(
        prove(&suffix_alias).is_err(),
        "the suffix must not re-store a constant"
    );

    let mut user_suffix = code;
    user_suffix.instructions.pop();
    user_suffix.instructions.extend([
        instruction(32, 1, 0x08, None),
        instruction(33, 1, 0x57, None),
        instruction(34, 1, 0xb1, None),
    ]);
    assert!(
        prove(&user_suffix).is_ok(),
        "a closed suffix may contain user effects"
    );
}
