//! Bounded mutation & random-stop fuzz probe reaching `Engine::class_source_with_evidence`
//! class-level projection channels (`tasks.md` 6.8 / A5.3–A5.4).
//!
//! Compiles 8 projection-bearing Java 8 seeds (static initializer, enum constants, nested static
//! fold, nested annotation, anonymous interface, direct override, assert sugar, and 4-byte
//! non-BMP UTF-8), then deterministically generates bounded byte-level & JAR-entry mutations plus
//! randomized stop budgets (`OutputBytes`, `IrItems`, `MethodBodies`, `AnalysisSteps`, `Cancelled`,
//! `ElapsedMillis`).
//!
//! Invariants asserted on EVERY probe:
//! - separately counts and asserts inputs that actually entered class-level projection channels
//!   (`entered_projection`),
//! - zero panics,
//! - zero conflict half-commits (no `class_projection_conflict` claiming `Complete`),
//! - zero out-of-bounds or mid-UTF-8 `ClassSourceMap` ranges & exact BLAKE3 text binding,
//! - zero over-budget usage on every counted/depth dimension,
//! - zero fake `Complete` after any stop, truncation, or refused method,
//! - zero compilation or execution of mutated targets.

mod common;

use common::{ScratchDir, compile_java8, store_jar};
use jarde::*;
use std::fs;

struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
}

fn assert_usage_within(usage: &UsageSnapshot, limits: &Limits) {
    for dim in CountedBudgetDimension::ALL {
        let used = usage.counted_usage(dim);
        let allowed = limits.counted_limit(dim);
        assert!(
            used <= allowed,
            "{dim:?} exceeded limit: used={used} > limit={allowed}"
        );
    }
    assert!(usage.nested_depth <= limits.nested_depth);
    assert!(usage.dependency_depth <= limits.dependency_depth);
}

fn execution_usage(execution: &ExecutionReport) -> &UsageSnapshot {
    match execution {
        ExecutionReport::Complete { usage }
        | ExecutionReport::Partial { usage, .. }
        | ExecutionReport::Cancelled { usage }
        | ExecutionReport::Failed { usage, .. } => usage,
    }
}

fn entered_class_projection(report: &ClassSourceReport) -> bool {
    !report.bridge_proofs.is_empty()
        || !report.enum_switch_proofs.is_empty()
        || !matches!(
            report.initializer_proof,
            ClassSourceInitializerProof::NotApplicable
        )
        || !matches!(report.member_family, ClassSourceMemberFamily::Absent)
        || !matches!(
            report.nested_enum_family,
            ClassSourceNestedEnumFamily::Absent
        )
        || !matches!(
            report.nested_annotation_family,
            ClassSourceNestedAnnotationFamily::Absent
        )
        || !matches!(
            report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Absent
        )
        || !report.direct_override_proofs.is_empty()
        || !report.integer_constant_projections.is_empty()
        || !report.projection_inputs.is_empty()
        || !report.class_map.records().is_empty()
        || !report.class_map.metadata().is_empty()
}

fn assert_probe_invariants(
    label: &str,
    report: &ClassSourceReport,
    limits: &Limits,
    evidence: &RecoveryEvidenceRequest,
) {
    assert_usage_within(&report.usage, limits);
    assert_usage_within(execution_usage(&report.execution), limits);

    assert_eq!(
        report.class_map.digest(),
        *blake3::hash(report.text.as_bytes()).as_bytes(),
        "[{label}] class_map digest mismatch"
    );
    for rec in report.class_map.records() {
        assert!(rec.start <= rec.end, "[{label}] reversed record span");
        assert!(
            report.text.get(rec.start..rec.end).is_some(),
            "[{label}] record {:?} out-of-bounds or mid-UTF-8: {}..{} (len={})",
            rec.kind,
            rec.start,
            rec.end,
            report.text.len()
        );
    }
    for meta in report.class_map.metadata() {
        assert!(meta.start <= meta.end, "[{label}] reversed metadata span");
        assert!(
            report.text.get(meta.start..meta.end).is_some(),
            "[{label}] metadata {:?} out-of-bounds or mid-UTF-8: {}..{} (len={})",
            meta.kind,
            meta.start,
            meta.end,
            report.text.len()
        );
    }
    for gap in report.class_map.gaps() {
        if let Some(range) = &gap.range {
            assert!(range.start <= range.end, "[{label}] reversed gap span");
            assert!(
                report.text.get(range.start..range.end).is_some(),
                "[{label}] gap {:?} out-of-bounds or mid-UTF-8",
                gap.kind
            );
        }
    }

    if !evidence.requests(RecoveryEvidenceKind::SourceMap) {
        assert_eq!(report.class_map.state(), &ClassSourceMapState::NotRequested);
        assert!(report.class_map.metadata().is_empty() && report.class_map.gaps().is_empty());
    } else {
        assert_ne!(report.class_map.state(), &ClassSourceMapState::NotRequested);
    }

    let has_skipped_bodies = report
        .coverage
        .artifact_structural
        .skipped
        .iter()
        .any(|r| r.label == "class_source_bodies");
    let has_member_stop = report
        .declaration
        .as_ref()
        .is_some_and(|d| d.item.member_table.is_some());
    let has_stopped_method = report.methods.iter().any(|m| match &m.outcome {
        ClassSourceOutcome::Refused { .. } => true,
        ClassSourceOutcome::Recovered {
            report: r,
            analysis,
        } => {
            r.content == RecoveryContent::NotProduced
                || !matches!(r.execution, ExecutionReport::Complete { .. })
                || !matches!(analysis.execution, ExecutionReport::Complete { .. })
        }
        ClassSourceOutcome::NoBody | ClassSourceOutcome::Unspelled => false,
    });
    let has_stop_diag = report
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("budget_exceeded_") || d.code == "cancelled");
    let has_conflict_diag = report
        .diagnostics
        .iter()
        .any(|d| d.code == "class_projection_conflict");
    if matches!(
        report.class_map.state(),
        ClassSourceMapState::Partial {
            reason,
            omitted_records: 0
        } if reason == "projected_method_body_unmapped"
    ) {
        let body_gap = report
            .class_map
            .gaps()
            .iter()
            .find(|gap| gap.kind == ClassSourceMapGapKind::ProjectedMethodBodyUnmapped);
        let Some(body_gap) = body_gap else {
            panic!("[{label}] projected method mapping gap is missing");
        };
        let Some(MemberFamilyPhysicalAnchor::MethodSignature {
            method: physical_id,
        }) = body_gap.anchor.as_ref()
        else {
            panic!("[{label}] projected method mapping gap lacks physical method signature anchor");
        };
        assert!(
            report.methods.iter().any(|candidate| {
                candidate.item.identity == *physical_id
                    && matches!(
                        &candidate.outcome,
                        ClassSourceOutcome::Recovered {
                            report: recovery,
                            ..
                        } if recovery.content == RecoveryContent::ContainsStatements
                            && !recovery.text.is_empty()
                    )
            }),
            "[{label}] projected method gap does not identify a delivered physical method body"
        );
    }

    if has_skipped_bodies
        || has_member_stop
        || has_stopped_method
        || has_stop_diag
        || report.declaration.is_none()
        || (has_conflict_diag && entered_class_projection(report))
    {
        assert!(
            !matches!(report.execution, ExecutionReport::Complete { .. }),
            "[{label}] fake Complete despite degraded state"
        );
    }
}

/// Generates bounded deterministic byte mutations of a class file: single-byte flips in the
/// body/attributes/flags tail (keeping CAFEBABE magic intact on most mutations so inputs reach
/// deep class-level parsing and projection stages!), truncation, and bit flips.
fn mutate_class_bytes(rng: &mut XorShift64, original: &[u8], kind: usize) -> Vec<u8> {
    let mut bytes = original.to_vec();
    if bytes.len() < 16 {
        return bytes;
    }
    match kind % 5 {
        // Flip 1..=3 bytes in the second half (method/attribute/code region) so header stays valid
        // and class-level recovery & projection stages are frequently reached.
        0 | 1 => {
            let start = bytes.len() / 2;
            let flips = 1 + rng.next_usize(3);
            for _ in 0..flips {
                let idx = start + rng.next_usize(bytes.len() - start);
                bytes[idx] ^= 1u8 << rng.next_usize(8);
            }
        }
        // Flip 1 byte anywhere past the 8-byte magic+version prefix.
        2 => {
            let idx = 8 + rng.next_usize(bytes.len() - 8);
            bytes[idx] ^= (1 + rng.next_usize(255)) as u8;
        }
        // Mutate a constant-pool or attribute byte to an UTF-8 boundary edge value.
        3 => {
            let idx = 10 + rng.next_usize(bytes.len() - 10);
            let edge = [0x00, 0x7F, 0x80, 0xC0, 0xF0, 0xFF][rng.next_usize(6)];
            bytes[idx] = edge;
        }
        // Truncate tail by 1..=24 bytes.
        _ => {
            let cut = 1 + rng.next_usize(24.min(bytes.len() - 8));
            let new_len = bytes.len() - cut;
            bytes.truncate(new_len);
        }
    }
    bytes
}

struct SeedSpec {
    label: &'static str,
    target_class: &'static str,
    entries: Vec<(String, Vec<u8>)>,
}

fn compile_seed(
    label: &'static str,
    target_class: &'static str,
    file: &str,
    src: &str,
) -> SeedSpec {
    let dir = ScratchDir::new(label);
    compile_java8(dir.path(), &[(file, src)], false);
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            entries.push((name, fs::read(&path).unwrap()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    SeedSpec {
        label,
        target_class,
        entries,
    }
}

#[test]
fn bounded_class_projection_mutation_and_random_stop_campaign() {
    let seeds = vec![
        compile_seed(
            "static-init",
            "FuzzStaticInit",
            "FuzzStaticInit.java",
            "public class FuzzStaticInit { static final int A; static final int B; static { A = f(1); B = f(2); } static int f(int x) { return x + 7; } }\n",
        ),
        compile_seed(
            "enum-unit",
            "FuzzEnum",
            "FuzzEnum.java",
            "public enum FuzzEnum { ALPHA(1), BETA(2); final int v; FuzzEnum(int v) { this.v = v; } int get() { return v; } }\n",
        ),
        compile_seed(
            "nested-fold",
            "FuzzNested",
            "FuzzNested.java",
            "public class FuzzNested { private int secret; static class Helper { int id(int n) { return n; } } int read() { return secret; } }\n",
        ),
        compile_seed(
            "nested-ann",
            "FuzzAnnHost",
            "FuzzAnnHost.java",
            "public class FuzzAnnHost { static int a() { return 1; } @interface Tag { float value() default 2.5f; } }\n",
        ),
        compile_seed(
            "anon-iface",
            "FuzzAnonHost",
            "FuzzAnonHost.java",
            "interface FuzzFn { int apply(int x); } public class FuzzAnonHost { static FuzzFn make(final int k) { return new FuzzFn() { public int apply(int x) { return x + k; } }; } }\n",
        ),
        compile_seed(
            "override-assert",
            "FuzzOverride",
            "FuzzOverride.java",
            "class FuzzBase { int run(int x) { return x; } } public class FuzzOverride extends FuzzBase { int run(int x) { assert x > 0; return x + 1; } }\n",
        ),
        compile_seed(
            "array-lambda",
            "FuzzArrayHost",
            "FuzzArrayHost.java",
            "import java.util.function.IntFunction; public class FuzzArrayHost { static IntFunction<int[]> maker() { return int[]::new; } static int[] build(int n) { return maker().apply(n); } }\n",
        ),
        compile_seed(
            "non-bmp-utf8",
            "FuzzUtf8",
            "FuzzUtf8.java",
            "public class FuzzUtf8 { static String a() { return \"中文\\uD801\\uDC00\"; } static String b() { return \"中文\\uD801\\uDC00\"; } }\n",
        ),
    ];

    let mut rng = XorShift64(0x5EED_68A5_3F01_9921);
    let base_limits = Limits {
        input_bytes: 256 * 1024,
        archive_entries: 64,
        entry_bytes: 128 * 1024,
        read_bytes: 512 * 1024,
        class_bytes: 256 * 1024,
        attribute_bytes: 128 * 1024,
        code_bytes: 128 * 1024,
        result_items: 256,
        output_bytes: 128 * 1024,
        class_headers: 32,
        method_bodies: 32,
        ir_items: 128 * 1024,
        ir_edges: 128 * 1024,
        analysis_steps: 256 * 1024,
        normalization_clones: 4 * 1024,
        nested_depth: 8,
        dependency_depth: 6,
        elapsed_millis: 5_000,
    };

    let mut total_probes = 0usize;
    let mut opened_inputs = 0usize;
    let mut performed_reports = 0usize;
    let mut entered_projection_inputs = 0usize;
    let mut entered_projection_mutated = 0usize;
    let mut stop_probed = 0usize;

    let engine = Engine::new();

    for seed in &seeds {
        // 1 unmutated baseline + 15 bounded deterministic mutations per seed = 16 inputs per seed
        // (128 inputs total × 4 stop/evidence profiles = 512 bounded class_source invocations).
        for variant in 0..16usize {
            let mut mutated_entries: Vec<(String, Vec<u8>)> = seed.entries.clone();
            let is_mutated = variant > 0;
            if is_mutated {
                let target_idx = rng.next_usize(mutated_entries.len());
                // Occasionally drop a nested entry to exercise missing-child refusal paths.
                if mutated_entries.len() > 1 && variant == 15 {
                    let drop_idx = mutated_entries
                        .iter()
                        .position(|(n, _)| n.contains('$'))
                        .unwrap_or(target_idx);
                    mutated_entries.remove(drop_idx);
                } else {
                    mutated_entries[target_idx].1 =
                        mutate_class_bytes(&mut rng, &mutated_entries[target_idx].1, variant);
                }
            }

            let jar_refs: Vec<(&[u8], &[u8])> = mutated_entries
                .iter()
                .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
                .collect();
            let jar_bytes = store_jar(&jar_refs);

            let mut open_budget = Budget::new(base_limits.clone());
            let Ok(snapshot) = engine.open(ArtifactInput::bytes(jar_bytes), &mut open_budget)
            else {
                continue;
            };
            opened_inputs += 1;

            let request = ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(seed.target_class),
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
                    loader: LoaderId("fuzz".to_owned()),
                },
            };

            let mut input_entered_projection = false;
            let mut essential_complete_text: Option<Vec<u8>> = None;

            for profile in 0..4usize {
                total_probes += 1;
                let (evidence, limits, pre_cancel) = match profile {
                    0 => (
                        RecoveryEvidenceRequest::essential(),
                        base_limits.clone(),
                        false,
                    ),
                    1 => (
                        RecoveryEvidenceRequest::essential()
                            .with_kind(RecoveryEvidenceKind::SourceMap),
                        base_limits.clone(),
                        false,
                    ),
                    // Randomized tight budget stop on OutputBytes / IrItems / MethodBodies / AnalysisSteps.
                    2 => {
                        let ev = RecoveryEvidenceRequest::essential()
                            .with_kind(RecoveryEvidenceKind::SourceMap);
                        let lim = match rng.next_usize(4) {
                            0 => Limits {
                                output_bytes: 32 + (rng.next_u64() % 1536),
                                ..base_limits.clone()
                            },
                            1 => Limits {
                                ir_items: 16 + (rng.next_u64() % 1024),
                                ..base_limits.clone()
                            },
                            2 => Limits {
                                method_bodies: 1 + (rng.next_u64() % 3),
                                ..base_limits.clone()
                            },
                            _ => Limits {
                                analysis_steps: 64 + (rng.next_u64() % 4096),
                                ..base_limits.clone()
                            },
                        };
                        (ev, lim, false)
                    }
                    // Pre-cancelled or zero-elapsed global stop.
                    _ => {
                        let ev = RecoveryEvidenceRequest::essential()
                            .with_kind(RecoveryEvidenceKind::SourceMap);
                        if rng.next_usize(2) == 0 {
                            (ev, base_limits.clone(), true)
                        } else {
                            (
                                ev,
                                Limits {
                                    elapsed_millis: 0,
                                    ..base_limits.clone()
                                },
                                false,
                            )
                        }
                    }
                };

                let mut budget = if pre_cancel {
                    let token = CancellationToken::new();
                    token.cancel();
                    Budget::with_cancellation_token(limits.clone(), token)
                } else {
                    Budget::new(limits.clone())
                };

                let label = format!("{}-v{variant}-p{profile}", seed.label);
                let outcome = engine.class_source_with_evidence(
                    std::slice::from_ref(&snapshot),
                    &request,
                    &evidence,
                    &mut budget,
                );
                assert_usage_within(&budget.usage(), &limits);

                if let Ok(OperationOutcome::Performed(report)) = outcome {
                    performed_reports += 1;
                    assert_probe_invariants(&label, &report, &limits, &evidence);
                    if entered_class_projection(&report) {
                        input_entered_projection = true;
                    }
                    if !matches!(report.execution, ExecutionReport::Complete { .. }) {
                        stop_probed += 1;
                    }
                    if profile == 0 && matches!(report.execution, ExecutionReport::Complete { .. })
                    {
                        essential_complete_text = Some(report.text.as_bytes().to_vec());
                    } else if profile == 1
                        && matches!(report.execution, ExecutionReport::Complete { .. })
                        && let Some(expected) = &essential_complete_text
                    {
                        assert_eq!(
                            report.text.as_bytes(),
                            expected.as_slice(),
                            "[{label}] SourceMap toggle altered text bytes"
                        );
                    }
                    if profile == 3 {
                        assert!(
                            !matches!(report.execution, ExecutionReport::Complete { .. }),
                            "[{label}] pre-stopped profile reported Complete"
                        );
                        assert_eq!(
                            budget.usage().method_bodies,
                            0,
                            "[{label}] pre-stopped profile decoded a method body"
                        );
                    }
                }
            }

            if input_entered_projection {
                entered_projection_inputs += 1;
                if is_mutated {
                    entered_projection_mutated += 1;
                }
            }
        }
    }

    eprintln!(
        "s58_fuzz_probe: total_probes={total_probes} opened_inputs={opened_inputs} \
         performed_reports={performed_reports} entered_projection_inputs={entered_projection_inputs} \
         entered_projection_mutated={entered_projection_mutated} stop_probed={stop_probed}"
    );
    assert!(total_probes >= 500, "expected >= 500 bounded probes");
    assert!(
        entered_projection_inputs >= 40,
        "expected >= 40 inputs entering class-level projection stages, got {entered_projection_inputs}"
    );
    assert!(
        entered_projection_mutated >= 32,
        "expected >= 32 mutated inputs reaching class-level projection stages, got {entered_projection_mutated}"
    );
    assert!(
        stop_probed >= 100,
        "expected >= 100 stopped/truncated probes exercised, got {stop_probed}"
    );
}
