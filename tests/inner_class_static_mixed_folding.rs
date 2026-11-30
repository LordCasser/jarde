//! Acceptance tests of change `recover-inner-class-static-mixed-folding` — extended by
//! `recover-inner-class-instance-folding` to fold the family's non-static candidate in the same
//! assembly: a family that mixes direct static member rows with one non-static candidate folds
//! **every** member into the enclosing class's own source unit, with the instance child's
//! synthetic capture elided inside that text.
//!
//! The anchors the proposals fix:
//!
//! 1. the patrol's frozen N1 family: `static class Stat` and `class Inner` fold together, the
//!    synthetic `this$0` capture (constructor parameter, field, write) and the `access$000`
//!    bridge are elided, constructions state the qualified syntax, and the whole family set
//!    recompiles under `--release 8`, verifies under `-Xverify:all`, and prints exactly what
//!    the original class files print (`10`/`7`/`13`);
//! 2. the three frozen variants — two statics beside one non-static, one beside one, and the
//!    pure non-static family — each recompile as their single folded unit and reproduce the
//!    original runs;
//! 3. the boundaries: the separated per-class presentations stay byte-for-byte what they were,
//!    and budget or cancellation stops the whole fold atomically.

use jarde::class_source::{
    ClassSourceMemberFamily, ClassSourceMemberProjection, ClassSourceReport,
};
use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new(label: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-mixed-fold-{label}-{}-{nonce}-{}",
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

/// One family compiled from its source exactly the way the patrol's fixtures were: `--release 8`
/// with `-g:none`, one jar entry per produced class file.
fn compile_family(label: &str, source: &str) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let temp = TestDirectory::new(label);
    let file = source
        .split_once("class ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .map(|name| format!("{name}.java"))
        .expect("the source states a class");
    std::fs::write(temp.path().join(&file), source).expect("the family source is written");
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none", "-encoding", "UTF-8"])
        .arg(&file)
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

/// The class-source report of one named class, under the source-map evidence every fold's
/// provenance anchors need.
fn source_of(jar: &[u8], class: &str) -> ClassSourceReport {
    source_with(jar, class, task_limits())
}

/// The same open and class-source request as [`source_of`], keeping the snapshot those bytes
/// were read from so a later query addresses that read rather than a second copy.
fn source_snapshot(jar: &[u8], class: &str) -> (Engine, ArtifactSnapshot, ClassSourceReport) {
    let engine = Engine::new();
    let mut budget = Budget::new(task_limits());
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
        .expect("the family jar opens");
    let report = class_source_of(&engine, &snapshot, class, &mut budget);
    (engine, snapshot, report)
}

fn class_source_of(
    engine: &Engine,
    snapshot: &ArtifactSnapshot,
    class: &str,
    budget: &mut Budget,
) -> ClassSourceReport {
    let request = ClassSourceRequest {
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
    };
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);
    match engine.class_source_with_evidence(
        std::slice::from_ref(snapshot),
        &request,
        &evidence,
        budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("one family answers one class-source request: {other:?}"),
    }
}

fn task_limits() -> Limits {
    jarde::facade::task_limits(&[]).expect("the task defaults are bounded")
}

fn source_with(jar: &[u8], class: &str, limits: Limits) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = Budget::new(limits);
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
        .expect("the family jar opens");
    class_source_of(&engine, &snapshot, class, &mut budget)
}

/// Compile one family's recovered units as one `--release 8` set — the folded root beside the
/// separated sibling units a mixed family still states (a pool-spelled `X$Inner` reference
/// resolves against the sibling unit's own top-level declaration, never the binary classpath) —
/// then run the recompiled set itself under `-Xverify:all` and return what the run printed: the
/// runtime classpath puts the recompiled classes first, so the run executes the recovered text's
/// own binary and not the original class the compile used for symbol resolution.
fn recompile_family_set_and_run(
    label: &str,
    units: &[(&str, &str)],
    main_class: &str,
    jar: &[u8],
) -> String {
    let temp = TestDirectory::new(label);
    let mut files = Vec::new();
    for (name, text) in units {
        let file = temp.path().join(format!("{name}.java"));
        std::fs::write(&file, text).expect("the recovered unit is written");
        files.push(file);
    }
    let deps = temp.path().join("deps");
    std::fs::create_dir_all(&deps).expect("the dependency directory is created");
    std::fs::write(deps.join("family.jar"), jar).expect("the family jar is written");
    let compiled = Command::new("javac")
        .arg("--release")
        .arg("8")
        .arg("-encoding")
        .arg("UTF-8")
        .arg("-cp")
        .arg(deps.join("family.jar"))
        .args(&files)
        .current_dir(temp.path())
        .output()
        .expect("javac runs");
    if !compiled.status.success() {
        // Show the errors beside the offending units before failing the assertion.
        for (name, text) in units {
            eprintln!("--- {name}.java ---\n{text}");
        }
    }
    assert!(
        compiled.status.success(),
        "the family set {} recompiles under --release 8:\n{}",
        main_class,
        String::from_utf8_lossy(&compiled.stderr)
    );
    let run = Command::new("java")
        .args([
            "-Xverify:all",
            "-cp",
            &format!(".:{}", deps.join("family.jar").display()),
        ])
        .arg(main_class)
        .current_dir(temp.path())
        .output()
        .expect("java runs");
    assert!(
        run.status.success(),
        "the recompiled {} verifies and runs:\n{}",
        main_class,
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("the run prints text")
}

/// The patrol's frozen N1 family, replayed from its committed class bytes (SHA-verified in the
/// evidence directory): the static `Stat` beside the non-static `Inner` that captures `base`.
fn n1_jar() -> Vec<u8> {
    jar_of(&[
        (
            b"N1.class",
            include_bytes!(
                "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/N1.class"
            ),
        ),
        (
            b"N1$Inner.class",
            include_bytes!(
                "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/N1$Inner.class"
            ),
        ),
        (
            b"N1$Stat.class",
            include_bytes!(
                "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/N1$Stat.class"
            ),
        ),
    ])
}

const MV3_SOURCE: &str = r#"public class MV3 {
    private int base = 4;
    static class StatA { int a() { return 5; } }
    static class StatB extends StatA { int b() { return a() + 1; } }
    class Inner {
        int tag;
        Inner(int t) { this.tag = t; }
        int total() { return tag + base; }
    }
    Inner make(int t) { return new Inner(t); }
    public static void main(String[] args) {
        System.out.println(new StatB().b());
        System.out.println(new MV3().make(2).total());
    }
}
"#;

const MV2_SOURCE: &str = r#"public class MV2 {
    static class Stat { int m() { return 11; } }
    class Inner {
        int tag;
        Inner(int t) { this.tag = t; }
        int total() { return tag * 2; }
    }
    public static void main(String[] args) {
        System.out.println(new Stat().m());
        System.out.println(new MV2().new Inner(4).total());
    }
}
"#;

const MV1_SOURCE: &str = r#"public class MV1 {
    class Inner { int v() { return 9; } }
    int run() { return new Inner().v(); }
    public static void main(String[] args) { System.out.println(new MV1().run()); }
}
"#;

#[test]
fn s1_raw_access_bridge_field_keeps_the_source_spelling_at_projection() {
    let jar = include_bytes!("fixtures/s1-raw-projections/bridge/input.jar");
    let report = source_of(jar, "N1");
    assert!(
        report.text.contains("return this.tag + N1.this.𐐀base;"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("access$000"), "{}", report.text);
    assert!(matches!(
        report.member_family,
        ClassSourceMemberFamily::PreparedFold {
            projection: ClassSourceMemberProjection::Projected { .. },
            ..
        }
    ));
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.identity.name.0 == b"access$000"),
        "physical bridge remains in the method census"
    );
}

/// Byte offset just after the constant pool. Long and Double each consume an extra index slot.
fn constant_pool_end(class_bytes: &[u8]) -> (u16, usize) {
    assert!(
        class_bytes.len() >= 10,
        "class file is shorter than its header"
    );
    let count = u16::from_be_bytes([class_bytes[8], class_bytes[9]]);
    let mut offset = 10usize;
    let mut index = 1u16;
    while index < count {
        let tag = class_bytes[offset];
        offset += 1;
        match tag {
            1 => {
                let length = usize::from(u16::from_be_bytes([
                    class_bytes[offset],
                    class_bytes[offset + 1],
                ]));
                offset += 2 + length;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => offset += 4,
            7 | 8 | 16 | 19 | 20 => offset += 2,
            15 => offset += 3,
            5 | 6 => {
                offset += 8;
                index += 1;
            }
            other => panic!("unsupported constant-pool tag {other} at index {index}"),
        }
        index += 1;
    }
    assert_eq!(
        index, count,
        "the walker did not finish on constant_pool_count"
    );
    (count, offset)
}

/// Append an unreferenced `CONSTANT_Class` for `com/missing/Type` at the pool end.
///
/// Later class-file bytes, including `this_class`, the superclass, and members, shift as a block.
fn class_with_unused_missing_type(class_bytes: &[u8]) -> Vec<u8> {
    let (count, pool_end) = constant_pool_end(class_bytes);
    let utf8_index = count;
    let name = b"com/missing/Type";
    let mut inserted = Vec::with_capacity(name.len() + 6);
    inserted.push(1);
    inserted.extend_from_slice(&(u16::try_from(name.len()).unwrap()).to_be_bytes());
    inserted.extend_from_slice(name);
    inserted.push(7);
    inserted.extend_from_slice(&utf8_index.to_be_bytes());
    let new_count = count
        .checked_add(2)
        .expect("the constant pool has room for the unused class");
    let mut patched = Vec::with_capacity(class_bytes.len() + inserted.len());
    patched.extend_from_slice(&class_bytes[..8]);
    patched.extend_from_slice(&new_count.to_be_bytes());
    patched.extend_from_slice(&class_bytes[10..pool_end]);
    patched.extend_from_slice(&inserted);
    patched.extend_from_slice(&class_bytes[pool_end..]);
    patched
}

fn jar_with_subject_class(jar: &[u8], subject: &[u8]) -> Vec<u8> {
    use flate2::bufread::DeflateDecoder;
    use rawzip::{CompressionMethod, ZipArchive, ZipArchiveWriter, path::EntryPath};
    use std::io::{Cursor, Read, Write};

    let archive = ZipArchive::from_slice(jar).expect("the fixture jar opens");
    let mut entries = archive.entries();
    let mut files = Vec::new();
    let mut replaced = false;
    while let Some(header) = entries.next_entry().expect("the jar entry header reads") {
        let name = header.file_path().as_ref().to_vec();
        let entry = archive
            .get_entry(header.wayfinder())
            .expect("the jar entry is addressable");
        let mut bytes = Vec::new();
        if header.compression_method() == CompressionMethod::STORE {
            let mut reader = entry.verifying_reader(Cursor::new(entry.data()));
            reader
                .read_to_end(&mut bytes)
                .expect("the stored entry verifies");
        } else {
            let decoder = DeflateDecoder::new(entry.data());
            let mut reader = entry.verifying_reader(decoder);
            reader
                .read_to_end(&mut bytes)
                .expect("the deflated entry verifies");
        }
        if name == b"N1.class" {
            bytes = subject.to_vec();
            replaced = true;
        }
        files.push((name, bytes));
    }
    assert!(replaced, "the jar does not hold N1.class");
    let mut output = Cursor::new(Vec::new());
    {
        let mut writer = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in &files {
            let (mut entry, config) = writer
                .new_file(EntryPath::verbatim(name.clone()))
                .compression_method(CompressionMethod::STORE)
                .start()
                .expect("the zip entry starts");
            let mut body = config.wrap(&mut entry);
            body.write_all(bytes).expect("the zip entry body writes");
            let (_, descriptor) = body.finish().expect("the zip entry checksum finishes");
            entry.finish(descriptor).expect("the zip entry finishes");
        }
        writer.finish().expect("the zip finishes");
    }
    output.into_inner()
}

/// `N1.class` from the same jar the closed-scope test opens.
fn n1_class(jar: &[u8]) -> Vec<u8> {
    use rawzip::ZipArchive;
    use std::io::{Cursor, Read};

    let archive = ZipArchive::from_slice(jar).expect("the fixture jar opens");
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().expect("the jar entry header reads") {
        if header.file_path().as_ref() != b"N1.class" {
            continue;
        }
        let entry = archive
            .get_entry(header.wayfinder())
            .expect("N1.class is addressable");
        let mut bytes = Vec::new();
        if header.compression_method() == rawzip::CompressionMethod::STORE {
            let mut reader = entry.verifying_reader(Cursor::new(entry.data()));
            reader.read_to_end(&mut bytes).expect("N1.class verifies");
        } else {
            let decoder = flate2::bufread::DeflateDecoder::new(entry.data());
            let mut reader = entry.verifying_reader(decoder);
            reader.read_to_end(&mut bytes).expect("N1.class verifies");
        }
        return bytes;
    }
    panic!("the jar does not hold N1.class");
}

/// A closed jar whose `N1.class` only gains an unused missing class still states `access$000`.
#[test]
fn an_unused_missing_class_keeps_the_access_bridge() {
    let input = include_bytes!("fixtures/s1-raw-projections/bridge/input.jar");
    let jar = jar_with_subject_class(input, &class_with_unused_missing_type(&n1_class(input)));
    let engine = Engine::new();
    let mut budget = Budget::new(task_limits());
    let snapshot = match engine.open(ArtifactInput::bytes(jar), &mut budget) {
        Ok(snapshot) => snapshot,
        Err(error) => panic!("the jar with the unused missing class did not open: {error:?}"),
    };
    let report = class_source_of(&engine, &snapshot, "N1", &mut budget);
    assert!(report.text.contains("access$000"), "{}", report.text);
}

/// A second opened snapshot is outside the fold's closed-jar census, so the fold must not hide
/// `access$000` from the same jar and class.
#[test]
fn s1_raw_access_bridge_stays_in_source_when_another_snapshot_is_open() {
    let jar = include_bytes!("fixtures/s1-raw-projections/bridge/input.jar");
    let other = include_bytes!("fixtures/p3-stated-rows/v8/Stated.class");
    let engine = Engine::new();
    let mut budget = Budget::new(task_limits());
    let jar_snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
        .expect("the family jar opens");
    let other_snapshot = engine
        .open(ArtifactInput::bytes(other.to_vec()), &mut budget)
        .expect("the second class snapshot opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("N1"),
        },
        environment: EnvironmentRequest {
            snapshot: jar_snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);
    let content = [jar_snapshot, other_snapshot];
    let report = match engine.class_source_with_evidence(&content, &request, &evidence, &mut budget)
    {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("the class-source request failed with another snapshot open: {other:?}"),
    };
    assert!(report.text.contains("access$000"), "{}", report.text);
}

#[test]
fn s1_raw_access_bridge_remains_a_mentions_symbol_target() {
    let jar = include_bytes!("fixtures/s1-raw-projections/bridge/input.jar");
    let (engine, snapshot, report) = source_snapshot(jar, "N1");
    assert!(!report.text.contains("access$000"), "{}", report.text);
    let owner = report
        .declaration
        .as_ref()
        .expect("the class declaration is published")
        .item
        .declaration
        .this_class
        .raw()
        .clone();
    let bridges: Vec<_> = report
        .methods
        .iter()
        .filter(|method| method.item.identity.name.0.starts_with(b"access$"))
        .map(|method| {
            (
                method.item.identity.name.clone(),
                method.item.identity.descriptor.clone(),
            )
        })
        .collect();
    assert!(
        !bridges.is_empty(),
        "physical access bridge remains in the method census"
    );
    let mut seen = Vec::new();
    let hit = bridges.iter().any(|(name, descriptor)| {
        let query = QueryRequest {
            relation: QueryRelation::MentionsSymbol,
            target: QueryTarget::Symbol {
                value: SymbolRef::Method {
                    owner: owner.clone(),
                    name: name.clone(),
                    descriptor: descriptor.clone(),
                },
            },
            physical: PhysicalView {
                snapshot: snapshot.id().clone(),
                scope: PhysicalScope::SnapshotAll,
            },
            consumers: ConsumerSchema::new(1, [ConsumerKind::Invocation]),
            max_items: 0,
            cursor: None,
        };
        let found = engine
            .query(&snapshot, &query, &mut Budget::new(task_limits()))
            .expect("MentionsSymbol for the access bridge runs");
        seen.extend(
            found
                .items
                .iter()
                .map(|item| (item.operation, item.target.clone())),
        );
        found.items.iter().any(|item| {
            item.operation == XrefOperation::InvokeStatic
                && matches!(
                    &item.target,
                    XrefTarget::Symbol {
                        value: SymbolRef::Method {
                            owner: found_owner,
                            name: found_name,
                            descriptor: found_descriptor,
                        },
                    } if found_owner == &owner && found_name == name && found_descriptor == descriptor
                )
        })
    });
    assert!(
        hit,
        "no InvokeStatic MentionsSymbol item names the access bridge; items={seen:?}"
    );
}

#[test]
fn s1_supplementary_capture_field_keeps_its_exact_write_origin() {
    let jar = include_bytes!("fixtures/s1-synthetic-field-origin/supplementary.jar");
    let report = source_of(jar, "N1");
    let ClassSourceMemberFamily::PreparedFold {
        members,
        projection: ClassSourceMemberProjection::Projected { derived },
    } = &report.member_family
    else {
        panic!(
            "the raw capture name must not prevent the family fold:\n{}",
            report.text
        );
    };
    assert!(
        report
            .text
            .contains("class Inner extends java.lang.Object {")
    );
    assert!(report.text.contains("return this.tag + N1.this.base;"));
    assert!(!report.text.contains("this$𐐀"));
    let write = derived
        .iter()
        .find(|entry| {
            entry.kind == jarde::class_source::MemberFamilyDerivedKind::HiddenCaptureWrite
        })
        .expect("the hidden capture write retains its physical source");
    assert!(write.anchors.iter().any(|anchor| matches!(
        anchor,
        jarde::class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, bci }
            if *bci == 2 && method.name.0 == b"<init>" && method.descriptor.0 == b"(LN1;I)V"
                && members.iter().any(|member|
                    member.relation.simple_name == "Inner" && method.owner == member.relation.child)
    )));
    let physical = source_of(jar, "N1$Inner");
    assert!(physical.text.contains("this.this$𐐀 = arg1;"));
    assert!(
        physical
            .fields
            .iter()
            .any(|field| field.item.name.raw().0 == b"this$\xed\xa0\x81\xed\xb0\x80")
    );
}

#[test]
fn n1_folds_stat_and_inner_together_with_the_synthetics_elided() {
    let jar = n1_jar();
    let report = source_of(&jar, "N1");
    // Both members fold into one nested assembly, in the root's own InnerClasses row order.
    assert!(
        report
            .text
            .contains("static class Stat extends java.lang.Object {"),
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("class Inner extends java.lang.Object {"),
        "{}",
        report.text
    );
    // The static subset's references state the source spelling.
    assert!(
        report.text.contains("new Stat().use(new N1())"),
        "{}",
        report.text
    );
    // The instance child's synthetic capture is elided: no `this$0` field declaration, no
    // synthetic constructor parameter, no capture write, and no `access$000` bridge.
    assert!(!report.text.contains("this$0"), "{}", report.text);
    assert!(report.text.contains("Inner(int arg2) {"), "{}", report.text);
    assert!(!report.text.contains("access$000"), "{}", report.text);
    // Constructions state the qualified syntax the three provable contexts lower to.
    assert!(
        report.text.contains("return new Inner(arg1);"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("new N1().new Inner(3).total()"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("return arg1.new Inner(9).total();"),
        "{}",
        report.text
    );
    // The captured outer read renders as the qualified this, with the hidden bridge's call
    // site re-spelled to the field it forwarded.
    assert!(
        report.text.contains("return this.tag + N1.this.base;"),
        "{}",
        report.text
    );
    // No code line keeps a folded member's pool spelling; the marker comments keep the
    // physical descriptors by design.
    for line in report.text.lines() {
        if !line.trim_start().starts_with("//") {
            assert!(!line.contains("N1$Stat"), "{line}");
            assert!(!line.contains("N1$Inner"), "{line}");
        }
    }
    let ClassSourceMemberFamily::PreparedFold {
        members,
        projection: ClassSourceMemberProjection::Projected { derived },
    } = &report.member_family
    else {
        panic!(
            "the mixed family folds both members: {:?}",
            report.member_family
        )
    };
    assert_eq!(
        members
            .iter()
            .map(|member| member.relation.simple_name.as_str())
            .collect::<Vec<_>>(),
        vec!["Inner", "Stat"]
    );
    assert_eq!(members[0].relation.access_flags, 0x0000);
    assert_eq!(members[1].relation.access_flags, 0x0008);
    assert!(
        derived.iter().any(|entry| entry.kind
            == jarde::class_source::MemberFamilyDerivedKind::MemberClassDeclaration)
    );
    assert!(derived.iter().any(
        |entry| entry.kind == jarde::class_source::MemberFamilyDerivedKind::HiddenAccessBridge
    ));
    assert!(
        derived
            .iter()
            .any(|entry| entry.kind
                == jarde::class_source::MemberFamilyDerivedKind::AccessBridgeCall)
    );
    assert!(derived.iter().any(
        |entry| entry.kind == jarde::class_source::MemberFamilyDerivedKind::HiddenCaptureField
    ));
    // The whole family set is the one folded unit now: it recompiles, verifies and runs.
    assert_eq!(
        recompile_family_set_and_run("n1", &[("N1", &report.text)], "N1", &jar),
        "10\n7\n13\n"
    );
    // The separated units keep their own flat presentations: the fold neither embeds nor
    // re-spells them.
    let inner = source_of(&jar, "N1$Inner");
    assert!(
        inner
            .text
            .starts_with("// jarde: presentation of `N1$Inner`"),
        "{}",
        inner.text
    );
    assert!(
        inner
            .text
            .contains("class N1$Inner extends java.lang.Object {"),
        "{}",
        inner.text
    );
    let stat = source_of(&jar, "N1$Stat");
    assert!(
        stat.text.starts_with("// jarde: presentation of `N1$Stat`"),
        "{}",
        stat.text
    );
    assert!(
        stat.text
            .contains("class N1$Stat extends java.lang.Object {"),
        "{}",
        stat.text
    );
}

#[test]
fn mixed_variants_recompile_as_their_folded_units_and_reproduce_the_baseline() {
    // Two static members beside one non-static candidate: all three fold — including the
    // sibling inheritance between the statics — and the single unit reproduces the run.
    let (jar, _) = compile_family("mv3", MV3_SOURCE);
    let report = source_of(&jar, "MV3");
    assert!(
        report
            .text
            .contains("static class StatA extends java.lang.Object {"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("static class StatB extends StatA {"),
        "{}",
        report.text
    );
    assert!(report.text.contains("new StatB().b()"), "{}", report.text);
    assert!(
        report.text.contains("return new Inner(arg1);"),
        "{}",
        report.text
    );
    assert!(matches!(
        &report.member_family,
        ClassSourceMemberFamily::PreparedFold {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } if members.len() == 3
    ));
    assert_eq!(
        recompile_family_set_and_run("mv3", &[("MV3", &report.text)], "MV3", &jar),
        "6\n6\n"
    );

    // One static member beside one non-static candidate — the N1 shape with fully recovered
    // bodies: both fold, and the qualified `new MV2().new Inner(4)` renders from the fresh
    // allocation qualifier.
    let (jar, _) = compile_family("mv2", MV2_SOURCE);
    let report = source_of(&jar, "MV2");
    assert!(
        report
            .text
            .contains("static class Stat extends java.lang.Object {"),
        "{}",
        report.text
    );
    assert!(report.text.contains("new Stat().m()"), "{}", report.text);
    assert!(
        report.text.contains("new MV2().new Inner(4).total()"),
        "{}",
        report.text
    );
    assert!(matches!(
        &report.member_family,
        ClassSourceMemberFamily::PreparedFold {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } if members.len() == 2
    ));
    assert_eq!(
        recompile_family_set_and_run("mv2", &[("MV2", &report.text)], "MV2", &jar),
        "11\n8\n"
    );
}

#[test]
fn pure_non_static_family_folds_too() {
    let (jar, _) = compile_family("mv1", MV1_SOURCE);
    let report = source_of(&jar, "MV1");
    // The pure instance family takes the same fold road with an empty static set: the capture
    // machinery has nothing to elide (this Inner captures nothing javac did not already
    // state), and the implicit-this construction renders without its synthetic argument.
    assert!(
        report
            .text
            .contains("class Inner extends java.lang.Object {"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("return new Inner().v();"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("this$0"), "{}", report.text);
    assert!(matches!(
        &report.member_family,
        ClassSourceMemberFamily::PreparedFold {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } if members.len() == 1
    ));
    assert_eq!(
        recompile_family_set_and_run("mv1", &[("MV1", &report.text)], "MV1", &jar),
        "9\n"
    );
    // The separated presentation of the same child stays byte-for-byte flat.
    let inner = source_of(&jar, "MV1$Inner");
    assert!(
        inner
            .text
            .contains("class MV1$Inner extends java.lang.Object {"),
        "{}",
        inner.text
    );
}

#[test]
fn budget_and_cancellation_stop_the_mixed_fold_atomically() {
    let (jar, _) = compile_family("mv2-budget", MV2_SOURCE);
    let full = source_of(&jar, "MV2");
    let mut low = task_limits();
    low.output_bytes = full.usage.output_bytes.saturating_sub(1);
    let stopped = source_with(&jar, "MV2", low);
    assert!(
        !stopped.text.contains("static class Stat"),
        "{}",
        stopped.text
    );
    let cancellation = jarde::CancellationToken::new();
    let engine = Engine::new();
    let mut budget = Budget::with_cancellation_token(task_limits(), cancellation.clone());
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.clone()), &mut budget)
        .expect("the family jar opens");
    cancellation.cancel();
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("MV2"),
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
    };
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);
    match engine.class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &evidence,
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => {
            assert!(
                !report.text.contains("static class Stat"),
                "{}",
                report.text
            );
            assert!(!matches!(
                &report.member_family,
                ClassSourceMemberFamily::PreparedStatic {
                    projection: ClassSourceMemberProjection::Projected { .. },
                    ..
                }
            ));
        }
        // A run cancelled before its first member is an `Incomplete` selection: no class was
        // prepared, so no fold was published either — the all-or-nothing answer either way.
        Ok(OperationOutcome::Incomplete(_)) => {}
        other => panic!("a cancelled run still answers: {other:?}"),
    }
}

const UNICODE_CAPTURE_OWNER_SOURCE: &str = r#"public class UnicodeCaptureOwner {
    static class 𐐀Value { int number() { return 47; } }

    class 𐐀Read {
        𐐀Value value;
        𐐀Read(𐐀Value value) { this.value = value; }
        int read() { return value.number(); }
    }

    𐐀Read make(𐐀Value value) { return new 𐐀Read(value); }

    public static void main(String[] args) {
        UnicodeCaptureOwner owner = new UnicodeCaptureOwner();
        System.out.println(owner.make(new 𐐀Value()).read());
    }
}
"#;

#[test]
fn removed_capture_keeps_its_origin_before_a_non_bmp_retained_parameter() {
    let (jar, _) = compile_family("unicode-capture-owner", UNICODE_CAPTURE_OWNER_SOURCE);
    let report = source_of(&jar, "UnicodeCaptureOwner");
    let ClassSourceMemberFamily::PreparedFold {
        members,
        projection: ClassSourceMemberProjection::Projected { derived },
    } = &report.member_family
    else {
        panic!(
            "the capture child folds beside its static sibling: {:?}\n{}",
            report.member_family, report.text
        );
    };
    let mut folded = members
        .iter()
        .map(|member| member.relation.simple_name.as_str())
        .collect::<Vec<_>>();
    folded.sort_unstable();
    assert_eq!(folded, vec!["𐐀Read", "𐐀Value"]);
    // The retained parameter keeps its own non-BMP type spelling, and the capture it followed
    // is gone from the declaration.
    assert!(
        report
            .text
            .contains("class 𐐀Read extends java.lang.Object {"),
        "{}",
        report.text
    );
    assert!(report.text.contains("𐐀Read(𐐀Value "), "{}", report.text);
    assert!(!report.text.contains("this$0"), "{}", report.text);
    let read = members
        .iter()
        .find(|member| member.relation.simple_name == "𐐀Read")
        .expect("the capture child is one of the folded members");
    // The physical constructor the removal anchors name is the child's own declaration.
    let constructor = read
        .child
        .methods
        .iter()
        .map(|method| &method.item.identity)
        .find(|identity| identity.name.0 == b"<init>")
        .expect("the child report keeps its physical constructor");
    assert_eq!(constructor.owner, read.relation.child);
    let parameter = derived
        .iter()
        .find(|entry| {
            entry.kind == jarde::class_source::MemberFamilyDerivedKind::HiddenConstructorParameter
        })
        .expect("the removed capture parameter keeps its physical origin");
    assert_eq!(
        report.text.get(parameter.start..parameter.end),
        Some("𐐀Read("),
        "{}",
        report.text
    );
    assert!(
        parameter.anchors.iter().any(|anchor| matches!(
            anchor,
            jarde::class_source::MemberFamilyPhysicalAnchor::ConstructorParameter {
                method,
                index: 0,
            } if method == constructor
        )),
        "{:?}",
        parameter.anchors
    );
    let write = derived
        .iter()
        .find(|entry| {
            entry.kind == jarde::class_source::MemberFamilyDerivedKind::HiddenCaptureWrite
        })
        .expect("the removed capture write keeps its physical origin");
    assert!(
        write.anchors.iter().any(|anchor| matches!(
            anchor,
            jarde::class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, .. }
                if method == constructor
        )),
        "{:?}",
        write.anchors
    );
    // With an empty classpath jar, only the folded unit satisfies compilation and runtime.
    assert_eq!(
        recompile_family_set_and_run(
            "unicode-capture-owner",
            &[("UnicodeCaptureOwner", &report.text)],
            "UnicodeCaptureOwner",
            &jar_of(&[])
        ),
        "47\n"
    );
}
