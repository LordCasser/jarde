//! MethodHandle references preserve raw identities through spelling and closed helper projection.
use jarde::*;
use jarde_jvm::ir::Quality;

fn recovered(bytes: &[u8], evidence: RecoveryEvidenceRequest) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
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
    match engine
        .class_source_with_evidence(&[snapshot], &request, &evidence, &mut budget)
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source outcome: {other:?}"),
    }
}

fn body<'a>(report: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    let raw = jarde_reader::model::JvmBytes::from_unicode(name);
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw() == &raw)
        .unwrap();
    match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!("the named member was not recovered: {other:?}"),
    }
}

fn equivalent(bytes: &[u8], check: impl Fn(&ClassSourceReport)) {
    let mut text = None;
    for evidence in [
        RecoveryEvidenceRequest::essential(),
        RecoveryEvidenceRequest::all(),
    ] {
        let report = recovered(bytes, evidence);
        check(&report);
        if let Some(previous) = text {
            assert_eq!(report.text, previous);
        }
        text = Some(report.text);
    }
}

fn source_code(report: &ClassSourceReport) -> String {
    report
        .text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
#[cfg(feature = "test-support")]
fn captured_this_helper_uses_the_same_complete_class_census() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
    let mut previous = None;
    for (selection, evidence) in [
        ("essential", RecoveryEvidenceRequest::essential()),
        ("all", RecoveryEvidenceRequest::all()),
    ] {
        let reader_before = jarde_reader::observation::snapshot();
        let ir_before = jarde_jvm::observation::snapshot();
        let report = recovered(input, evidence);
        let reader_after = jarde_reader::observation::snapshot();
        let ir = ir_before.since(jarde_jvm::observation::snapshot());
        println!(
            "S1_HELPER_COUNTS {}",
            serde_json::json!({
                "selection": selection,
                "read_attempts": reader_after.read_attempts - reader_before.read_attempts,
                "read_bytes": reader_after.read_bytes - reader_before.read_bytes,
                "body_decodes": reader_after.body_decode_attempts - reader_before.body_decode_attempts,
                "ir_starts": ir.starts,
                "ir_completions": ir.completions,
            })
        );
        assert!(
            report.text.contains("omitted physical lambda helper"),
            "{}",
            report.text
        );
        assert!(
            !source_code(&report).contains("lambda$run$0"),
            "{}",
            report.text
        );
        assert_eq!(body(&report, "run").quality, Quality::Structured);
        assert!(
            report
                .methods
                .iter()
                .any(|method| method.item.name.raw().0 == b"lambda$run$0"
                    && method.item.access_flags == 0x1002)
        );
        if let Some(text) = previous {
            assert_eq!(report.text, text);
        }
        previous = Some(report.text);
    }
}

#[test]
fn omitted_lambda_helper_remains_a_mentions_symbol_target() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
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
    assert!(
        !source_code(&report).contains("lambda$run$0"),
        "{}",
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
    let method = report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == b"lambda$run$0" && method.item.access_flags == 0x1002
        })
        .expect("the omitted helper stays in the physical method table");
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
        .expect("MentionsSymbol for the omitted helper runs");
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
        "no BootstrapArgument MentionsSymbol item names the omitted helper; items={:?}",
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
fn cancellation_before_class_source_does_not_publish_the_omitted_lambda_helper() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
    let physical = b"lambda$run$0";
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
    budget.cancellation_token().cancel();
    match engine.class_source_with_evidence(
        &[snapshot],
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    ) {
        Err(Error::Cancelled { .. }) => {}
        Ok(OperationOutcome::Performed(report)) => {
            assert!(
                !matches!(report.execution, ExecutionReport::Complete { .. }),
                "a cancelled request completed the omission: {:?}",
                report.execution
            );
            assert!(
                !report.text.contains("omitted physical lambda helper"),
                "{}",
                report.text
            );
            if report.text.is_empty() {
                let listed = report.methods.iter().any(|method| {
                    method.item.name.raw().0 == physical && method.item.access_flags == 0x1002
                });
                if !listed {
                    assert!(
                        matches!(
                            report.execution,
                            ExecutionReport::Cancelled { .. } | ExecutionReport::Partial { .. }
                        ),
                        "empty text and an empty method table are not a cancellation or partial stop: {:?}",
                        report.execution
                    );
                }
            } else {
                let spelling = std::str::from_utf8(physical).expect("the helper name is unicode");
                assert!(
                    source_code(&report).contains(spelling),
                    "non-empty text hid the physical helper\n{}",
                    report.text
                );
            }
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(
                matches!(
                    candidates.execution,
                    ExecutionReport::Cancelled { .. } | ExecutionReport::Partial { .. }
                ),
                "cancellation before the request published no class text, but the stop is not cancellation or partial: {:?}",
                candidates.execution
            );
        }
        other => {
            panic!("cancellation before class source published an unexpected outcome: {other:?}")
        }
    }
}

#[test]
fn stopped_lambda_report_drops_the_helper_name_before_the_method_table() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
    let physical = b"lambda$run$0";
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
            &[snapshot],
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source outcome: {other:?}"),
    };
    assert!(
        !source_code(&report).contains("lambda$run$0"),
        "default budget still publishes the physical helper\n{}",
        report.text
    );
    // One byte below the complete output stops the lambda omission charge atomically:
    // the physical helper remains declared in non-comment source and in the method table,
    // and no omission comment is published.
    let cap = report.usage.output_bytes.saturating_sub(1);
    let engine = Engine::new();
    let mut budget = task_budget(&[BudgetOverride::OutputBytes { limit: cap }]).unwrap();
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
    let report = match engine.class_source_with_evidence(
        &[snapshot],
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("output budget {cap} did not perform the class report: {other:?}"),
    };
    assert!(
        matches!(
            report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                },
                ..
            }
        ),
        "output budget {cap} did not stop on OutputBytes: execution={:?}; usage={:?}",
        report.execution,
        report.usage
    );
    assert!(
        source_code(&report).contains("lambda$run$0"),
        "stopped report omitted the physical helper without funding omission:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("omitted physical lambda helper"),
        "stopped report published the omission comment"
    );
    assert!(
        report.methods.iter().any(|method| {
            method.item.name.raw().0 == physical && method.item.access_flags == 0x1002
        }),
        "the stopped report dropped the physical helper from the method table"
    );
}

#[test]
fn ir_items_exhausted_before_lambda_omission_keeps_the_physical_helper() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
    let physical = b"lambda$run$0";
    let engine = Engine::new();
    let mut budget = task_budget(&[BudgetOverride::IrItems { limit: 1019 }]).unwrap();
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
    let report = match engine.class_source_with_evidence(
        &[snapshot],
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("ir_items 1019 did not perform the class report: {other:?}"),
    };
    assert!(
        matches!(
            report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::IrItems,
                },
                ..
            }
        ),
        "ir_items 1019 did not stop on IrItems: execution={:?}; usage={:?}",
        report.execution,
        report.usage
    );
    assert!(
        source_code(&report).contains("lambda$run$0"),
        "ir_items 1019 stopped without the physical helper in non-comment source\n{}",
        report.text
    );
    assert!(
        !report.text.contains("omitted physical lambda helper"),
        "ir_items 1019 published the omission comment\n{}",
        report.text
    );
    assert!(
        report.methods.iter().any(|method| {
            method.item.name.raw().0 == physical && method.item.access_flags == 0x1002
        }),
        "ir_items 1019 dropped the physical helper from the method table"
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

#[test]
fn an_unused_missing_class_keeps_the_closed_lambda_helper() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
    let physical = b"lambda$run$0";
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
    let spelling = std::str::from_utf8(physical).expect("the helper name is unicode");
    assert!(
        source_code(&report).contains(spelling),
        "the unused missing class still omitted the helper from non-comment source\n{}",
        report.text
    );
    assert!(
        !report.text.contains("omitted physical lambda helper"),
        "{}",
        report.text
    );
    assert!(
        report.methods.iter().any(|method| {
            method.item.name.raw().0 == physical && method.item.access_flags == 0x1002
        }),
        "the missing-class jar dropped the physical helper from the method table"
    );
}

/// `Subject.class` from the same jar the closed-scope test opens.
///
/// `SingleClass` refuses a zip snapshot (`environment_policy_snapshot_kind_mismatch`), so the
/// independent class is this entry's own bytes, not a second policy on the archive.
fn subject_class(jar: &[u8]) -> Vec<u8> {
    use rawzip::ZipArchive;
    use std::io::{Cursor, Read};

    let archive = ZipArchive::from_slice(jar).expect("the fixture jar opens");
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().expect("the jar entry header reads") {
        if header.file_path().as_ref() != b"Subject.class" {
            continue;
        }
        assert_eq!(
            header.compression_method(),
            rawzip::CompressionMethod::STORE,
            "Subject.class in this fixture is stored"
        );
        let entry = archive
            .get_entry(header.wayfinder())
            .expect("Subject.class is addressable");
        let mut verified = entry.verifying_reader(Cursor::new(entry.data()));
        let mut bytes = Vec::new();
        verified
            .read_to_end(&mut bytes)
            .expect("Subject.class verifies");
        return bytes;
    }
    panic!("the jar does not hold Subject.class");
}

#[test]
fn an_open_class_keeps_the_lambda_helper_the_closed_jar_omits() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/captured-this-ascii.jar");
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(subject_class(input)), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Subject"),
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
            loader: LoaderId("app".into()),
        },
    };
    let report = match engine
        .class_source_with_evidence(
            &[snapshot],
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source outcome: {other:?}"),
    };
    assert!(
        !report.text.contains("omitted physical lambda helper"),
        "{}",
        report.text
    );
    let method = report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == b"lambda$run$0" && method.item.access_flags == 0x1002
        })
        .expect("the helper stays in the physical method table");
    let name = method.item.name.raw().clone();
    let descriptor = method.item.descriptor.raw().clone();
    let physical = std::str::from_utf8(&name.0).expect("the located helper name is unicode");
    assert!(
        method.text.contains(physical),
        "the open class dropped the helper declaration from its method record: {}",
        method.text
    );
    assert!(
        source_code(&report).contains(physical),
        "the open class source omits the helper name from non-comment text:\n{}",
        source_code(&report)
    );
    assert!(
        report.methods.iter().any(|method| {
            method.item.name.raw() == &name && method.item.descriptor.raw() == &descriptor
        }),
        "the open class removed the physical method"
    );
}

#[test]
fn named_method_handles_keep_legal_names_and_constructor_new() {
    for input in [
        include_bytes!("fixtures/s1-lambda-handle-names/static-reference-ascii.jar").as_slice(),
        include_bytes!("fixtures/s1-lambda-handle-names/static-reference-bmp.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/static-reference-supplementary.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/static-reference-underscore.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/unbound-lambda-ascii.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/unbound-lambda-bmp.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/unbound-lambda-supplementary.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/unbound-lambda-underscore.jar"),
        include_bytes!("fixtures/s1-lambda-handle-names/constructor-reference.jar"),
    ] {
        equivalent(input, |report| {
            assert_eq!(body(report, "run").quality, Quality::Structured)
        });
    }
}

fn refuses(inputs: &[&[u8]], raw: &[u8]) {
    for input in inputs {
        equivalent(input, |report| {
            let run = body(report, "run");
            assert_eq!(run.quality, Quality::Fallback, "{}", run.text);
            assert!(run.text.contains("raw method name"), "{}", run.text);
            assert!(run.text.contains(&format!("{raw:?}")), "{}", run.text);
            assert!(run.lambdas.iter().all(|site| !site.presented()));
        });
    }
}

#[test]
fn named_method_handle_calls_refuse_unspellable_names() {
    refuses(
        &[
            include_bytes!("fixtures/s1-lambda-handle-names/static-reference-dash.jar"),
            include_bytes!("fixtures/s1-lambda-handle-names/unbound-lambda-dash.jar"),
        ],
        b"bad-name",
    );
}

#[test]
fn named_method_handle_calls_refuse_surrogates_without_diagnostic_tokens() {
    refuses(
        &[
            include_bytes!("fixtures/s1-lambda-handle-names/static-reference-surrogate.jar"),
            include_bytes!("fixtures/s1-lambda-handle-names/unbound-lambda-surrogate.jar"),
        ],
        &[0xed, 0xa0, 0x80],
    );
}

#[test]
fn helper_projection_matches_supplementary_physical_names() {
    for (input, factory, marker) in [
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-ascii.jar").as_slice(),
            "Xcall",
            "omitted physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-bmp.jar"),
            "café",
            "omitted physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-supplementary.jar"),
            "𐐀",
            "omitted physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-underscore.jar"),
            "_",
            "omitted physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-rename-ascii.jar"),
            "Xcall",
            "renamed physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-rename-bmp.jar"),
            "café",
            "renamed physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-rename-supplementary.jar"),
            "𐐀",
            "renamed physical lambda helper",
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-rename-underscore.jar"),
            "_",
            "renamed physical lambda helper",
        ),
    ] {
        equivalent(input, |report| {
            assert!(report.text.contains(marker), "{}", report.text);
            assert_eq!(body(report, factory).quality, Quality::Structured);
            assert!(!report.text.contains('\u{fffd}'), "{}", report.text);
        });
    }
}

#[test]
fn closed_helper_rename_uses_the_declarations_alias_and_keeps_raw_identity() {
    for (input, raw) in [
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-rename-dash.jar").as_slice(),
            b"lambda$bad-name".as_slice(),
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-rename-surrogate.jar"),
            b"lambda$\xed\xa0\x80".as_slice(),
        ),
        (
            include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-surrogate.jar"),
            b"lambda$\xed\xa0\x80".as_slice(),
        ),
    ] {
        equivalent(input, |report| {
            assert!(
                report
                    .methods
                    .iter()
                    .any(|method| method.item.name.raw().0 == raw)
            );
            assert!(
                report.text.contains("renamed physical lambda helper"),
                "{}",
                report.text
            );
            assert!(report.text.contains("$jarde("), "{}", report.text);
            assert!(!source_code(report).contains("bad-name("));
            assert!(!source_code(report).contains("\\uD800("));
        });
    }
}

#[test]
fn an_unspellable_physical_helper_can_still_be_completely_inlined() {
    equivalent(
        include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-dash.jar"),
        |report| {
            assert!(
                report.text.contains("omitted physical lambda helper"),
                "{}",
                report.text
            );
            assert!(source_code(report).contains("arg0 + 3"));
            assert!(!source_code(report).contains("bad-name"));
        },
    );
}

#[test]
fn a_generated_prefix_does_not_authorize_an_unclosed_source_reference() {
    refuses(
        &[
            include_bytes!("fixtures/s1-lambda-handle-names/helper-nonprivate.jar"),
            include_bytes!("fixtures/s1-lambda-handle-names/helper-nonsynthetic.jar"),
            include_bytes!("fixtures/s1-lambda-handle-names/instance-nonprivate.jar"),
            include_bytes!("fixtures/s1-lambda-handle-names/instance-nonsynthetic.jar"),
            include_bytes!("fixtures/s1-lambda-handle-names/external-generated-dash.jar"),
        ],
        b"lambda$bad-name",
    );
}

#[test]
fn rejected_staged_aliases_do_not_publish_raw_invalid_calls() {
    equivalent(
        include_bytes!("fixtures/s1-lambda-handle-names/staged-alias-collision.jar"),
        |report| {
            let source = source_code(report);
            assert!(!source.contains("lambda$x-y("), "{source}");
            assert!(!source.contains("lambda$x?y("), "{source}");
        },
    );
}

#[test]
fn a_method_entry_requires_its_own_closed_source_name() {
    let input = include_bytes!("fixtures/s1-lambda-handle-names/helper-inline-dash.jar");
    let class = recovered(input, RecoveryEvidenceRequest::all());
    assert!(class.text.contains("omitted physical lambda helper"));
    let member = class
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .unwrap();
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(input.to_vec()), &mut budget)
        .unwrap();
    let domain = LoadDomain {
        loader: LoaderId("app".into()),
        parent_loader: None,
        delegation: DelegationPolicy::ParentFirst,
        roots: vec![LoadRoot::Container {
            origin: ContainerOrigin {
                snapshot: snapshot.id().clone(),
                root_container: ContainerId("root".into()),
                steps: Vec::new(),
            },
            prefix: ArchiveNameBytes(Vec::new()),
        }],
        module_mode: ModuleMode::ClassPath,
        external_override: RuntimeUncertainty::None,
        runtime_transformation: RuntimeUncertainty::None,
    };
    let request = MethodAnalysisRequest {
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
        method: member.item.identity.clone(),
        stages: AnalysisStage::ALL.to_vec(),
    };
    let recovered = engine
        .recover_method_with_evidence(
            &[snapshot],
            SourceTarget::JAVA_8,
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap();
    let body = recovered.recovery();
    assert_eq!(body.quality, Quality::Fallback, "{}", body.text);
    assert!(body.text.contains("raw method name"));
    assert!(body.lambdas.iter().all(|site| !site.presented()));
    assert_eq!(
        body.text,
        match &member.outcome {
            ClassSourceOutcome::Recovered { report, .. } => &report.text,
            other => panic!("missing physical method report: {other:?}"),
        }
        .as_str()
    );
}

#[test]
fn a_whole_method_quote_does_not_claim_to_present_its_legal_sibling_site() {
    equivalent(
        include_bytes!("fixtures/s1-lambda-handle-names/discarded-legal-site.jar"),
        |report| {
            let run = body(report, "run");
            assert_eq!(run.quality, Quality::Fallback);
            assert!(
                run.text
                    .contains("complete same-run method instruction envelope")
            );
            assert!(run.lambdas.iter().all(|site| !site.presented()));
            assert!(run.lambdas.iter().all(|site| site.refusal.is_some()));
        },
    );
}
