//! The first straight `finally` claim and its structured-body refusal boundary.

use jarde::*;
use jarde_jvm::method_ir::CanonicalEdgeKind;
use std::collections::BTreeSet;
use std::slice;

const STRAIGHT: &[u8] = include_bytes!("fixtures/p3-finally-straight/v8/FinallyNormal.class");
const BRANCHING: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
);
const LEAD_SNAPSHOT: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/finally-lead-snapshot/FinallyLeadSnapshot.class"
);
const COPY_DIVERGENT: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/copy-divergence/CleanupBoundaries.class"
);
const RANGE_NARROWED: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/range-narrowed/CleanupBoundaries.class"
);

fn source(bytes: &[u8], class: &str) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("bounded defaults");
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("frozen class opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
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
    match engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("class source completes")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one frozen class has one definition: {other:?}"),
    }
}

fn run_text(report: &ClassSourceReport) -> &str {
    &report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .expect("run method")
        .text
}

#[test]
fn a_straight_proved_copy_has_one_cleanup_and_returns_the_saved_local() {
    let report = source(STRAIGHT, "FinallyNormal");
    let text = run_text(&report);
    assert!(
        text.contains("try {\n            int local0 = mark(1);\n            return local0;\n        } finally {\n            mark(2);\n        }"),
        "{text}"
    );
    assert_eq!(text.matches("mark(2)").count(), 1, "{text}");
    assert!(!text.contains("@bytecode"), "{text}");
    let run = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .unwrap();
    let ClassSourceOutcome::Recovered { report, .. } = &run.outcome else {
        panic!("the complete run is recovered: {:?}", run.outcome);
    };
    let anchored: BTreeSet<u32> = report
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| segment.origin().bcis())
        .collect();
    for bci in [0, 1, 4, 5, 6, 9, 10, 11, 12, 13, 14, 17, 18, 19] {
        assert!(anchored.contains(&bci), "BCI {bci}: {anchored:?}");
    }
}

#[test]
fn a_branching_protected_body_stays_inside_structured_finally() {
    let report = source(BRANCHING, "ImplicitCleanup");
    let text = run_text(&report);
    assert!(text.contains("try {"), "{text}");
    assert!(text.contains("if (ImplicitCleanup.throwTry)"), "{text}");
    assert!(
        text.contains("throw ImplicitCleanup.TRY_FAILURE;"),
        "{text}"
    );
    assert!(text.contains("int local0 = mark(2);"), "{text}");
    assert!(text.contains("return local0;"), "{text}");
    assert!(text.contains("} finally {"), "{text}");
    assert_eq!(text.matches("cleanup();").count(), 1, "{text}");
    assert!(!text.contains("@bytecode"), "{text}");
}

#[test]
fn a_straight_lead_stays_before_the_protected_snapshot_return() {
    let report = source(LEAD_SNAPSHOT, "FinallyLeadSnapshot");
    let text = run_text(&report);
    assert!(
        text.contains(
            "FinallyLeadSnapshot.value = 41;\n        try {\n            int local0 = FinallyLeadSnapshot.value;\n            return local0;\n        } finally {\n            FinallyLeadSnapshot.value = 99;\n        }"
        ),
        "{text}"
    );
    assert_eq!(text.matches("value = 41").count(), 1, "{text}");
    assert_eq!(text.matches("value = 99").count(), 1, "{text}");
    assert!(!text.contains("@bytecode"), "{text}");
    let run = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .unwrap();
    let ClassSourceOutcome::Recovered { report, .. } = &run.outcome else {
        panic!("the complete run is recovered: {:?}", run.outcome);
    };
    let anchored: BTreeSet<u32> = report
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| segment.origin().bcis())
        .collect();
    for bci in [0, 2, 5, 8, 9, 11, 14, 15, 16, 17, 19, 22, 23] {
        assert!(anchored.contains(&bci), "BCI {bci}: {anchored:?}");
    }
}

#[test]
fn a_stack_value_crossing_the_protected_boundary_is_quoted() {
    // Move only start_pc from 5 to 2. The class still verifies, but BCI 0's pushed 41 now
    // survives across the exception boundary until the BCI 2 field write consumes it.
    let mut class = LEAD_SNAPSHOT.to_vec();
    let row = [0, 5, 0, 9, 0, 16, 0, 0];
    let offsets: Vec<usize> = class
        .windows(row.len())
        .enumerate()
        .filter_map(|(index, window)| (window == row).then_some(index))
        .collect();
    assert_eq!(
        offsets.len(),
        1,
        "the frozen class has one exact exception row"
    );
    class[offsets[0] + 1] = 2;
    let report = source(&class, "FinallyLeadSnapshot");
    let text = run_text(&report);
    assert!(!text.contains("} finally {"), "{text}");
    assert!(text.contains("@bytecode"), "{text}");
}

#[test]
fn a_divergent_copy_or_narrowed_range_stays_quoted() {
    for class in [COPY_DIVERGENT, RANGE_NARROWED] {
        let report = source(class, "CleanupBoundaries");
        let method = report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == b"snapshotReturn")
            .unwrap();
        let text = &method.text;
        assert!(!text.contains("} finally {"), "{text}");
        assert!(text.contains("@bytecode"), "{text}");
    }
}

#[test]
fn a_fused_finally_copy_quotes_member_instructions_not_the_numeric_envelope() {
    // Frozen FinallyOnce.escaping()V. Re-verified raw/canonical fusion: the refused node's
    // original starts are [6, 13]. Blocks 9 and 10 sit inside that numeric envelope and belong
    // to other blocks; this quote must not swallow them. Whole-graph ownership is a separate
    // contract, so other quotes are not required to cover 9 or 10.
    let bytes =
        include_bytes!("fixtures/p3-exception-only-catchall/negatives/external-entry.class");
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("bounded defaults");
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("frozen class opens");
    let content = slice::from_ref(&snapshot);
    let bytecode = engine
        .inspect_method_bytecode(
            &snapshot,
            ClassTarget::Root,
            MethodSelector {
                name: JvmBytes(b"escaping".to_vec()),
                descriptor: JvmBytes(b"()V".to_vec()),
            },
            &mut budget,
        )
        .expect("escaping is readable");
    let body = bytecode.inspection;
    assert!(body.stopped_at.is_none(), "the frozen method decoded");
    let request = MethodAnalysisRequest {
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
        }
        .build(content)
        .expect("single-class Java 8 environment"),
        method: PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: bytecode.source.location,
                class_bytes: bytecode.source.class_bytes,
                variant: PhysicalVariant::Base,
            },
            name: body.selector.name,
            descriptor: body.selector.descriptor,
        },
        stages: AnalysisStage::ALL.to_vec(),
    };
    let recover = |evidence| {
        engine
            .recover_method_with_evidence(
                content,
                jarde::SourceTarget::JAVA_8,
                &request,
                &evidence,
                &mut task_budget(&[]).expect("bounded defaults"),
            )
            .expect("method recovery answers")
    };
    let ordinary = recover(RecoveryEvidenceRequest::default());
    let all = recover(RecoveryEvidenceRequest::all());
    let full = all.recovery();
    assert_eq!(ordinary.recovery().text, full.text);
    assert!(ordinary.recovery().source_map.is_empty());

    let expected = [6, 13, 14, 17, 20, 21, 23, 26];
    let region = full
        .regions
        .iter()
        .find(|region| region.code == Some("jre_guard_finally_copy"))
        .expect("the finally copy is one region");
    assert!(!region.structured);
    assert!(
        region.blocks.contains(&6),
        "the fused region identity keeps original start 6: {:?}",
        region.blocks
    );
    assert!(
        !region.blocks.contains(&13),
        "fused member 13 is not its own region identity: {:?}",
        region.blocks
    );
    let message = region.message.as_deref().expect("the refusal is stated");
    let quote = full
        .source_map
        .segments()
        .iter()
        .find(|segment| {
            segment
                .text(&full.text)
                .lines()
                .any(|line| line.trim().strip_prefix("// ") == Some(message))
        })
        .expect("the mapped quote states the finally-copy refusal");
    let quoted: Vec<u32> = quote
        .text(&full.text)
        .lines()
        .find_map(|line| line.trim().strip_prefix("// @bytecode "))
        .expect("the quote names bytecode")
        .split_whitespace()
        .map(|bci| bci.parse().expect("a quoted BCI is a number"))
        .collect();
    assert_eq!(
        quoted, expected,
        "the quote must not swallow blocks 9 and 10 inside [6, 26]"
    );
    let origins = quote.origin();
    let anchored: Vec<u32> = std::iter::once(origins.primary())
        .chain(origins.derived())
        .map(|anchor| {
            assert_eq!(anchor.method(), Some(&request.method));
            anchor.bci()
        })
        .collect();
    assert_eq!(anchored, expected);
}

/// `run` with the protected range narrowed to `[6, 20)`: the `ifeq` at 3 and its fallthrough
/// both enter different protected blocks from outside the half-open range. Verifier-valid:
fn narrowed_entry_class() -> Vec<u8> {
    // The single exception table row `start=0, end=20, target=25, any` of the frozen class.
    let row = [0x00, 0x00, 0x00, 0x14, 0x00, 0x19, 0x00, 0x00];
    let hits = BRANCHING
        .windows(row.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == row).then_some(index))
        .collect::<Vec<_>>();
    let [at] = hits.as_slice() else {
        panic!("the frozen exception table row must be unique: {hits:?}")
    };
    let mut class = BRANCHING.to_vec();
    class[at + 1] = 6; // start_pc's low byte
    class
}

#[test]
fn a_branch_outside_the_protected_range_entering_the_finally_body_is_refused() {
    // The mutated original runs under `java -Xverify:all` with the same four paths as the
    // frozen class (recorded in the change's verification); the JDK run is not repeated here so
    // the default suite stays runnable without a JDK.
    let class = narrowed_entry_class();
    let report = source(&class, "ImplicitCleanup");
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .expect("run method");
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("run did not recover: {:?}", method.outcome)
    };
    let text = run_text(&report);
    assert_eq!(body.quality, jarde_jvm::ir::Quality::Fallback, "{text}");
    assert_eq!(body.representation, Representation::Mixed, "{text}");
    assert!(
        body.fallbacks.contains(&"jre_guard_finally_copy"),
        "{}: {:?}",
        text,
        body.fallbacks
    );
    // No structured `finally` clause is presented (the diagnostic names the refused copy), and
    // the unprotected test outside the range is still presented as an `if` with its own sources.
    assert!(
        !text.contains("} finally {") && !text.contains("try {"),
        "{text}"
    );
    assert!(text.contains("if (ImplicitCleanup.throwTry)"), "{text}");
    let mut quoted = text
        .lines()
        .filter_map(|line| line.split("@bytecode").nth(1))
        .flat_map(|rest| rest.split_whitespace())
        .map(|token| token.parse::<u32>().expect("a quoted BCI"))
        .collect::<Vec<_>>();
    quoted.sort_unstable();
    // Each refused copy quotes exactly its own instructions, once.
    assert_eq!(
        quoted,
        [6, 7, 10, 11, 14, 15, 16, 19, 20, 23, 24, 25, 26, 29, 30],
        "{text}"
    );
    // Every non-empty instruction of `run` keeps a visible source, quoted or presented.
    for bci in [
        0, 3, 6, 7, 10, 11, 14, 15, 16, 19, 20, 23, 24, 25, 26, 29, 30,
    ] {
        assert!(
            !body.text_of_bci(bci).is_empty(),
            "BCI {bci} has no visible source: {:?}\n{text}",
            body.source_map.segments()
        );
    }
}

/// `run` as a Java 5 (major 49) class whose BCI 7 `invokestatic mark` is replaced by an
/// equal-width `jsr` to a subroutine appended after the handler's rethrow: `astore_2;
/// invokestatic mark; ret 2`. Every original BCI, the exception range and the copies are
/// unchanged, so the saved-return `finally` candidate is otherwise exactly the frozen one; the
/// protected block now also leaves through a canonical `Call` edge.
fn jsr_call_class() -> Vec<u8> {
    let original = [0xb8, 0x00, 0x18, 0x57, 0xb2, 0x00, 0x1c, 0xbf];
    let hits = BRANCHING
        .windows(original.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == original).then_some(index))
        .collect::<Vec<_>>();
    let [at] = hits.as_slice() else {
        panic!("the frozen `mark(1); pop; athrow` sequence must be unique: {hits:?}")
    };
    let at = *at;
    assert_eq!(BRANCHING[at - 1], 0x04, "BCI 6 is `iconst_1`");
    let attribute = at - 7 - 14; // Code attribute: 6 header bytes, stack, locals, code_length
    let mut class = BRANCHING.to_vec();
    class[6..8].copy_from_slice(&49u16.to_be_bytes()); // major version
    class[attribute + 6..attribute + 8].copy_from_slice(&2u16.to_be_bytes()); // max_stack
    class[attribute + 8..attribute + 10].copy_from_slice(&3u16.to_be_bytes()); // max_locals
    class[at..at + 3].copy_from_slice(&[0xa8, 0x00, 0x18]); // jsr +24 -> BCI 31
    let code_end = attribute + 14 + 31;
    let subroutine = [0x4d, 0xb8, 0x00, 0x18, 0xa9, 0x02];
    class.splice(code_end..code_end, subroutine);
    for (at, length) in [(attribute + 2, 64), (attribute + 10, 31)] {
        class[at..at + 4].copy_from_slice(&(length + subroutine.len() as u32).to_be_bytes());
    }
    class
}

/// The canonical edges of `run` in `class`, read through the public method analysis.
fn canonical_edges(class: &[u8]) -> Vec<(u32, CanonicalEdgeKind, u32)> {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("bounded defaults");
    let snapshot = engine
        .open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("class opens");
    let content = slice::from_ref(&snapshot);
    let bytecode = engine
        .inspect_method_bytecode(
            &snapshot,
            ClassTarget::Root,
            MethodSelector {
                name: JvmBytes(b"run".to_vec()),
                descriptor: JvmBytes(b"()I".to_vec()),
            },
            &mut budget,
        )
        .expect("run is readable");
    let body = bytecode.inspection;
    let request = MethodAnalysisRequest {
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
        }
        .build(content)
        .expect("single-class Java 8 environment"),
        method: PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: bytecode.source.location,
                class_bytes: bytecode.source.class_bytes,
                variant: PhysicalVariant::Base,
            },
            name: body.selector.name,
            descriptor: body.selector.descriptor,
        },
        stages: AnalysisStage::ALL.to_vec(),
    };
    jarde_jvm::engine::analyze_method_ir(content, &request, &mut budget)
        .expect("run analyzes")
        .ir()
        .canonical()
        .expect("canonical CFG")
        .edges()
        .iter()
        .map(|edge| (edge.from().bci(), edge.kind(), edge.to().bci()))
        .collect()
}

#[test]
fn a_jsr_call_edge_in_the_protected_body_is_not_swallowed_by_the_saved_return_finally() {
    let class = jsr_call_class();
    let edges = canonical_edges(&class);
    // The original has no `jsr`; the variant's block at 6 leaves through a real `Call` edge
    // into the subroutine clone, and the clone returns to the continuation at 10.
    assert!(
        !canonical_edges(BRANCHING)
            .iter()
            .any(|(_, kind, _)| matches!(kind, CanonicalEdgeKind::Call { .. }))
    );
    let calls = edges
        .iter()
        .filter_map(|(from, kind, to)| match kind {
            CanonicalEdgeKind::Call { call_site } if *from == 6 => Some((*call_site, *to)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(calls, [(7, 31)], "{edges:?}");

    // The mutated original answers as the frozen class under `java -Xverify:all` (two JDKs, both
    // paths recorded in the change's verification); the JDK run is not repeated in this suite.
    let report = source(&class, "ImplicitCleanup");
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"run")
        .expect("run method");
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("run did not recover: {:?}", method.outcome)
    };
    // The `finally` certificate itself refuses the protected block (its body is not straight
    // Java code once it calls a subroutine), and no other rule reaches the rest through the call
    // context's edges: the whole method is quoted, each instruction once, with no `try`, no
    // `finally` and no Java statement. The refusal is the certificate's, not the later
    // `own_finally` edge check — that check is never reached for a `jsr` body.
    let text = run_text(&report);
    assert_eq!(body.quality, jarde_jvm::ir::Quality::Fallback, "{text}");
    assert_eq!(body.representation, Representation::Mixed, "{text}");
    assert_eq!(
        body.fallbacks,
        ["jre_guard_finally_copy", "jre_region_uncovered_blocks"],
        "{text}"
    );
    // Only the declaration and an empty body remain outside the comments.
    let java_lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect::<Vec<_>>();
    assert_eq!(
        java_lines,
        ["public static int run() {", "}"],
        "a refused jsr body presented Java: {text}"
    );
    let mut quoted = text
        .lines()
        .filter_map(|line| line.split("@bytecode").nth(1))
        .flat_map(|rest| rest.split_whitespace())
        .map(|token| token.parse::<u32>().expect("a quoted BCI"))
        .collect::<Vec<_>>();
    quoted.sort_unstable();
    let starts = [
        0, 3, 6, 7, 10, 11, 14, 15, 16, 19, 20, 23, 24, 25, 26, 29, 30, 31, 32, 35,
    ];
    assert_eq!(quoted, starts, "{text}");
    for bci in starts {
        assert!(
            !body.text_of_bci(bci).is_empty(),
            "BCI {bci} has no visible source: {text}"
        );
    }
}
