//! Array helper proof joins use the same-run physical site, then spell source names.
use jarde::*;

#[test]
fn array_helper_name_owner_and_descriptor_keep_supplementary_identity() {
    for (input, owner, factory, element) in [
        (
            include_bytes!("fixtures/s1-array-helper-raw/ascii.jar").as_slice(),
            "Subject",
            "arrayCtor",
            "int",
        ),
        (
            include_bytes!("fixtures/s1-array-helper-raw/helper-supplementary.jar"),
            "Subject",
            "𐐀",
            "int",
        ),
        (
            include_bytes!("fixtures/s1-array-helper-raw/owner-supplementary.jar"),
            "𐐀Subject",
            "arrayCtor",
            "int",
        ),
        (
            include_bytes!("fixtures/s1-array-helper-raw/element-supplementary.jar"),
            "Subject",
            "arrayCtor",
            "𐐀Item",
        ),
    ] {
        let mut previous = None;
        for evidence in [
            RecoveryEvidenceRequest::essential(),
            RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
            RecoveryEvidenceRequest::all(),
        ] {
            let engine = Engine::new();
            let mut budget = task_budget(&[]).unwrap();
            let snapshot = engine
                .open(ArtifactInput::bytes(input.to_vec()), &mut budget)
                .unwrap();
            let request = ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(owner),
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
                    loader: LoaderId("app".into()),
                },
            };
            let OperationOutcome::Performed(report) = engine
                .class_source_with_evidence(&[snapshot], &request, &evidence, &mut budget)
                .unwrap()
            else {
                panic!("the authored input must perform class-source recovery");
            };
            assert!(
                report.text.contains(&format!("{element}[]::new")),
                "{owner}.{factory}: {}",
                report.text
            );
            assert!(
                report.text.contains("array-constructor site(s)"),
                "{}",
                report.text
            );
            let raw_helper = JvmBytes::from_unicode(&format!("lambda${factory}$0"));
            assert!(
                report
                    .methods
                    .iter()
                    .any(|method| method.item.name.raw() == &raw_helper)
            );
            if let Some(text) = previous {
                assert_eq!(report.text, text);
            }
            previous = Some(report.text);
        }
    }
}

fn source_without_markers(report: &ClassSourceReport) -> String {
    report
        .text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A retained declaration is a non-marker line of that method's own text that still spells the
/// physical name. An omission marker on the class source is the other accepted projection.
fn retains_physical_declaration(text: &str, name: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        !trimmed.starts_with("//") && trimmed.contains(name)
    })
}

#[test]
fn omitted_array_helper_remains_a_mentions_symbol_target() {
    let input = include_bytes!("fixtures/s1-array-helper-raw/ascii.jar");
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(input.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Subject"),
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
            loader: LoaderId("app".into()),
        },
    };
    let report = match engine
        .class_source_with_evidence(
            std::slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source outcome: {other:?}"),
    };
    assert!(report.text.contains("int[]::new"), "{}", report.text);
    let helper_name = "lambda$arrayCtor$0";
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == helper_name.as_bytes())
        .expect("the array helper stays in the physical method table");
    let marked_omitted = report.text.contains("omitted physical helper");
    assert!(
        marked_omitted || !retains_physical_declaration(&method.text, helper_name),
        "physical name remains a retained method declaration\nmethod text:\n{}\nclass source:\n{}",
        method.text,
        report.text
    );
    assert!(
        marked_omitted || !source_without_markers(&report).contains(helper_name),
        "class source leaves the helper as an ordinary method\n{}",
        report.text
    );
    let owner = report
        .declaration
        .as_ref()
        .expect("the class declaration is published")
        .item
        .declaration
        .this_class
        .raw()
        .clone();
    let name = method.item.name.raw().clone();
    let descriptor = method.item.descriptor.raw().clone();
    let query = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner,
                name: name.clone(),
                descriptor: descriptor.clone(),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema::new(1, [ConsumerKind::Bootstrap]),
        max_items: 0,
        cursor: None,
    };
    let found = engine
        .query(&snapshot, &query, &mut task_budget(&[]).unwrap())
        .expect("MentionsSymbol for the omitted array helper runs");
    assert!(
        found.items.iter().any(|item| {
            item.operation == XrefOperation::BootstrapArgument
                && matches!(
                    &item.target,
                    XrefTarget::Symbol {
                        value: SymbolRef::Method {
                            name: found_name,
                            ..
                        },
                    } if found_name == &name
                )
        }),
        "no BootstrapArgument MentionsSymbol item names the omitted array helper; items={:?}",
        found
            .items
            .iter()
            .map(|item| (&item.operation, &item.target))
            .collect::<Vec<_>>()
    );
    assert!(
        report.methods.iter().any(|method| {
            method.item.name.raw() == &name && method.item.descriptor.raw() == &descriptor
        }),
        "source omission removed the physical method"
    );
}

#[test]
fn array_helper_stays_declared_when_another_snapshot_is_open() {
    let jar = include_bytes!("fixtures/s1-array-helper-raw/ascii.jar");
    let stated = include_bytes!("fixtures/p3-stated-rows/v8/Stated.class");
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let jar_snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
        .unwrap();
    let stated_snapshot = engine
        .open(ArtifactInput::bytes(stated.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Subject"),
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
            loader: LoaderId("app".into()),
        },
    };
    let report = match engine.class_source_with_evidence(
        &[jar_snapshot, stated_snapshot],
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("class source must perform while another snapshot is open: {other:?}"),
    };
    let source = source_without_markers(&report);
    let helper_name = "lambda$arrayCtor$0";
    assert!(
        source.contains(helper_name),
        "source dropped the physical helper name\n{source}"
    );
    assert!(
        !source.contains("int[]::new"),
        "source rewrote the array constructor\n{source}"
    );
    assert!(
        !report.text.contains("omitted physical helper"),
        "source marked the helper omitted\n{}",
        report.text
    );
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.name.raw().0 == helper_name.as_bytes()),
        "the physical method table dropped the array helper"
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
        if name == b"Subject.class" {
            bytes = subject.to_vec();
            replaced = true;
        }
        files.push((name, bytes));
    }
    assert!(replaced, "the jar does not hold Subject.class");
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

/// `Subject.class` from the same jar the closed-scope test opens.
fn subject_class(jar: &[u8]) -> Vec<u8> {
    use rawzip::ZipArchive;
    use std::io::{Cursor, Read};

    let archive = ZipArchive::from_slice(jar).expect("the fixture jar opens");
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().expect("the jar entry header reads") {
        if header.file_path().as_ref() != b"Subject.class" {
            continue;
        }
        let entry = archive
            .get_entry(header.wayfinder())
            .expect("Subject.class is addressable");
        let mut bytes = Vec::new();
        if header.compression_method() == rawzip::CompressionMethod::STORE {
            let mut reader = entry.verifying_reader(Cursor::new(entry.data()));
            reader
                .read_to_end(&mut bytes)
                .expect("Subject.class verifies");
        } else {
            let decoder = flate2::bufread::DeflateDecoder::new(entry.data());
            let mut reader = entry.verifying_reader(decoder);
            reader
                .read_to_end(&mut bytes)
                .expect("Subject.class verifies");
        }
        return bytes;
    }
    panic!("the jar does not hold Subject.class");
}

/// A closed jar whose `Subject.class` only gains an unused missing class still states the array helper.
#[test]
fn an_unused_missing_class_keeps_the_array_helper() {
    let input = include_bytes!("fixtures/s1-array-helper-raw/ascii.jar");
    let jar = jar_with_subject_class(
        input,
        &class_with_unused_missing_type(&subject_class(input)),
    );
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = match engine.open(ArtifactInput::bytes(jar), &mut budget) {
        Ok(snapshot) => snapshot,
        Err(error) => panic!("the jar with the unused missing class did not open: {error:?}"),
    };
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Subject"),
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
            loader: LoaderId("app".into()),
        },
    };
    let report = match engine.class_source_with_evidence(
        &[snapshot],
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("the missing-class jar did not perform class source: {other:?}"),
    };
    let source = source_without_markers(&report);
    let helper_name = "lambda$arrayCtor$0";
    assert!(
        source.contains(helper_name),
        "source dropped the physical helper name\n{source}"
    );
    assert!(
        !source.contains("int[]::new"),
        "source rewrote the array constructor\n{source}"
    );
    assert!(
        !report.text.contains("omitted physical helper"),
        "source marked the helper omitted\n{}",
        report.text
    );
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.name.raw().0 == helper_name.as_bytes()),
        "the physical method table dropped the array helper"
    );
}
