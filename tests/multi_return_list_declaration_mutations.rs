//! The multi-return loop finally's reused-slot declaration is decided by the
//! writes' own proven value types — the general null-lead and reference
//! constraint chain — not by any slot number, instruction offset, fixture name
//! or class-name admission. The fixed CF-16 Test5 shape is compiled here at
//! test time with javac, mutated along the axes the repository's mutation rule
//! names (rename members, change the constructed value, shift geometry, mix
//! incompatible writes), and recovered through the public
//! `Engine::class_source` entry (the `compile_sources` convention of
//! `s34_custom_container_acceptance`).
//!
//! The finally certificate that recovers this shape is itself deliberately
//! closed (`prove_multi_return_loop_finally` pins the 45-instruction order and
//! the resource/saved-return slot numbers), so the variants split honestly
//! into two groups: constant-pool-only changes keep the geometry and must
//! recover the equivalent declaration, while any instruction- or slot-level
//! change is refused by that certificate layer and must publish no fabricated
//! declaration. Depinning that certificate is a separate slice; the refusal
//! assertions here pin the honest behavior until then.

use jarde::*;
use std::slice;

struct ScratchDirectory(std::path::PathBuf);

impl ScratchDirectory {
    fn new(prefix: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "jarde-t5-mutation-{prefix}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("the scratch directory is created");
        Self(directory)
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compile the named sources together in `output` and return each class file's bytes. All
/// sources resolve each other in one javac transaction; the empty classpath/sourcepath keeps
/// the compilation independent of the host machine.
fn compile_sources(sources: &[(&str, &str)], output: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let empty = output.join("empty");
    std::fs::create_dir(&empty).expect("the empty Java lookup path is created");
    let mut paths = Vec::new();
    for (name, source) in sources {
        let path = output.join(format!("{name}.java"));
        std::fs::write(&path, source).expect("the fixture source is written");
        paths.push(path);
    }
    let mut command = std::process::Command::new("javac");
    command
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-classpath"])
        .arg(&empty)
        .arg("-sourcepath")
        .arg(&empty);
    for path in &paths {
        command.arg(path);
    }
    command.current_dir(output);
    let compiled = command.output().expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut classes = Vec::new();
    for (name, _) in sources {
        let bytes = std::fs::read(output.join(format!("{name}.class")))
            .expect("the compiled class file is read");
        classes.push((name.to_string(), bytes));
    }
    classes
}

fn compiled_class<'a>(compiled: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    &compiled
        .iter()
        .find(|(compiled_name, _)| compiled_name == name)
        .unwrap_or_else(|| panic!("the {name} class compiles"))
        .1
}

/// Recover the compiled class through the public Engine class-source entry and
/// return the body report of the named method.
fn recovered_body(class_name: &str, bytes: &[u8], method_name: &str) -> String {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("the recovery budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("the compiled variant opens");
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let report = match engine.class_source_with_evidence(
        slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("{class_name}: unexpected class-source result: {other:?}"),
    };
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == method_name.as_bytes())
        .unwrap_or_else(|| panic!("{class_name}: the {method_name} method is presented"));
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!(
            "{class_name}: the {method_name} body keeps its report: {:?}",
            method.outcome
        )
    };
    report.text.clone()
}

/// The fixed shape with every member name changed: the class, its four nested
/// interfaces, the method, the private cast helper and the loop-surface
/// methods. The cleanup call's name (`close`) is kept here so this variant
/// isolates the member-rename axis — the certificate reads the call's
/// identity, so the name itself is free and
/// `multi_return_loop_finally_structure.rs` renames it too. The method is
/// public so javac keeps the receiver call `invokevirtual` like the fixed
/// class's Java 11 build.
const RENAMED_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The renamed shape whose constructed value is a different `List`
/// implementation. The construction and the `List.add` call site keep the
/// same three-instruction geometry; only the constant pool changes. The
/// declaration must follow the proven value's actual type.
const VECTOR_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.Vector();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The shape with one extra leading `long` parameter: every local slot after
/// it moves, with the instruction stream untouched.
const SLOT_SHIFTED_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(long pad, Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The shape with one extra discarded call before the protected range: every
/// later instruction start shifts, with the slots untouched.
const BCI_SHIFTED_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        b.load(d);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The reused slot whose proven values do not converge: a pending `null` first
/// write, then a `String` write on one path and an `ArrayList` write on the
/// other. No common reference type exists, so no typed declaration may be
/// fabricated for the slot — least of all the method's `List` return.
const MIXED_WRITES_SOURCE: &str = r#"
public class MixedWritesProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.lang.Object probe(Seed a, Flow b, boolean extra) {
        Item c = this.describe(a);
        Stream d = b.f(c);
        java.lang.Object reused = null;
        try {
            if (extra) {
                reused = "text";
                return reused;
            }
            reused = new java.util.ArrayList();
            return reused;
        } finally {
            d.close();
        }
    }
}
"#;

#[test]
fn renamed_variant_declares_the_writes_common_proven_type() {
    let scratch = ScratchDirectory::new("renamed");
    let compiled = compile_sources(&[("RecoveryProbe", RENAMED_SOURCE)], &scratch.0);
    let bytes = compiled_class(&compiled, "RecoveryProbe");
    let body = recovered_body("RecoveryProbe", bytes, "probe");
    assert!(!body.contains("@bytecode"), "{body}");
    assert_eq!(body.matches("finally {").count(), 1, "{body}");
    assert_eq!(body.matches(".close();").count(), 1, "{body}");
    // The declaration converges on the constructed class the writes prove —
    // the same structural answer the fixed fixture earns under its own names.
    assert!(body.contains("java.util.ArrayList local5;"), "{body}");
    assert!(
        body.contains("local5 = new java.util.ArrayList();"),
        "{body}"
    );
}

#[test]
fn declared_type_follows_the_proven_value_not_a_list_whitelist() {
    let scratch = ScratchDirectory::new("vector");
    let compiled = compile_sources(&[("RecoveryProbe", VECTOR_SOURCE)], &scratch.0);
    let bytes = compiled_class(&compiled, "RecoveryProbe");
    let body = recovered_body("RecoveryProbe", bytes, "probe");
    assert!(!body.contains("@bytecode"), "{body}");
    assert_eq!(body.matches("finally {").count(), 1, "{body}");
    assert!(body.contains("java.util.Vector local5;"), "{body}");
    assert!(body.contains("local5 = new java.util.Vector();"), "{body}");
    assert!(!body.contains("java.util.ArrayList local"), "{body}");
    assert!(!body.contains("java.util.List local"), "{body}");
}

/// Both geometry-changing mutations recover the full statement once the certificate reads
/// structure instead of instruction coordinates: the finally is presented, the cleanup runs
/// once, and the reused slot's declaration follows the shifted slot the writes prove — the
/// declaration question this file exists for, answered on shapes the certificate now admits.
/// The certificate's own structural admission is exercised end to end, with a controlled
/// recompile-and-execute comparison, in `multi_return_loop_finally_structure.rs`.
#[test]
fn geometry_shifted_variants_recover_the_proven_declaration() {
    for (name, source, list_slot) in [
        ("slot-shift", SLOT_SHIFTED_SOURCE, "local7"),
        ("bci-shift", BCI_SHIFTED_SOURCE, "local5"),
    ] {
        let scratch = ScratchDirectory::new(name);
        let compiled = compile_sources(&[("RecoveryProbe", source)], &scratch.0);
        let bytes = compiled_class(&compiled, "RecoveryProbe");
        let body = recovered_body("RecoveryProbe", bytes, "probe");
        assert!(!body.contains("@bytecode"), "{name}: {body}");
        assert_eq!(body.matches("finally {").count(), 1, "{name}: {body}");
        assert_eq!(body.matches(".close();").count(), 1, "{name}: {body}");
        assert!(
            body.contains(&format!("java.util.ArrayList {list_slot};")),
            "{name}: {body}"
        );
        assert!(
            body.contains(&format!("{list_slot} = new java.util.ArrayList();")),
            "{name}: {body}"
        );
        assert!(!body.contains("java.util.Vector local"), "{name}: {body}");
    }
}

/// The mixed-writes counterexample: the reused slot's proven values (`String`,
/// then `ArrayList`) disagree, so the recovery must refuse the shape and must
/// not fabricate any common declaration — the method's `List`-return shape of
/// the fixed fixture must not be forced onto incompatible writes.
#[test]
fn non_convergent_reused_slot_publishes_no_fabricated_declaration() {
    let scratch = ScratchDirectory::new("mixed");
    let compiled = compile_sources(&[("MixedWritesProbe", MIXED_WRITES_SOURCE)], &scratch.0);
    let bytes = compiled_class(&compiled, "MixedWritesProbe");
    let body = recovered_body("MixedWritesProbe", bytes, "probe");
    assert!(body.contains("@bytecode"), "{body}");
    assert!(!body.contains("finally {"), "{body}");
    assert!(!body.contains("java.util.List reused"), "{body}");
    assert!(!body.contains("java.util.ArrayList reused"), "{body}");
    assert!(!body.contains("java.lang.String reused"), "{body}");
}
