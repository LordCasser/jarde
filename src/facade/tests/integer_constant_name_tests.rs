use super::*;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
const FIXED: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/cf12-integer-switch/baseline/IntegerSwitchAudit.original.class"
);

fn source(bytes: &[u8], name: &str, budget: &mut Budget) -> ClassSourceReport {
    source_with_snapshot(bytes, name, budget).0
}

fn source_with_snapshot(
    bytes: &[u8],
    name: &str,
    budget: &mut Budget,
) -> (
    ClassSourceReport,
    jarde_reader::artifact::ArtifactSnapshot,
    jarde_jvm::environment::ResolutionEnvironment,
) {
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), budget)
        .unwrap();
    let request = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::SingleClass,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let resolved = request.build(std::slice::from_ref(&snapshot)).unwrap();
    let OperationOutcome::Performed(report) = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(name),
                },
                environment: request,
            },
            budget,
        )
        .unwrap()
    else {
        panic!("class must be unique");
    };
    (report, snapshot, resolved)
}

fn ast_for_method(
    snapshot: &jarde_reader::artifact::ArtifactSnapshot,
    environment: &jarde_jvm::environment::ResolutionEnvironment,
    method: &PhysicalMethodId,
    budget: &mut Budget,
) -> jarde_java::report::ClassSourceMethodAst {
    let analyzed = jarde_jvm::analyze_method_ir(
        std::slice::from_ref(snapshot),
        &crate::ir::MethodAnalysisRequest {
            environment: environment.clone(),
            method: method.clone(),
            stages: jarde_jvm::ir::AnalysisStage::ALL.to_vec(),
        },
        budget,
    )
    .unwrap();
    let facts = recovery_facts(analyzed.ir().declaration(), analyzed.ir().code(), method);
    let request = jarde_java::RecoveryRequest::new(
        analyzed.ir(),
        &facts,
        jarde_java::SourceTarget::JAVA_8,
        environment.runtime.profile.clone(),
    );
    let recovered = jarde_java::report::recover_for_class_source(
        &request,
        budget,
        jarde_java::report::ClassSourceOptions {
            ast_retention: jarde_java::report::ClassSourceAstRetention::All,
            ..Default::default()
        },
        None,
    );
    assert!(recovered.report.produced());
    recovered
        .candidates
        .ast
        .expect("full class-source AST retained")
}

fn compiled(name: &str, text: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!(
        "jarde-cf12-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let java = dir.join(format!("{name}.java"));
    fs::write(&java, text).unwrap();
    let result = Command::new("javac")
        .args(["--release", "8", "-g", "-parameters", "-d"])
        .arg(&dir)
        .arg(&java)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = fs::read(dir.join(format!("{name}.class"))).unwrap();
    fs::remove_dir_all(dir).unwrap();
    bytes
}

use jarde_reader::ledger::{
    LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

#[derive(Debug)]
struct GroupCharges {
    count: AtomicUsize,
    cancel_at: usize,
    token: jarde_reader::budget::CancellationToken,
}
impl LedgerObserver for GroupCharges {
    fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
        if matches!(site, LedgerSite::Charge(_)) {
            let n = self.count.fetch_add(1, Ordering::SeqCst) + 1;
            if n == self.cancel_at {
                self.token.cancel();
            }
        }
    }
    fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
}
fn counted_budget(cancel_at: usize) -> (Budget, Arc<GroupCharges>) {
    let mut budget = task_budget(&[]).unwrap();
    let observer = Arc::new(GroupCharges {
        count: AtomicUsize::new(0),
        cancel_at,
        token: budget.cancellation_token(),
    });
    let entry =
        Budget::with_cancellation_token(budget.limits().clone(), budget.cancellation_token());
    budget.with_ledger(
        OperationLedger::new(&entry).with_observer(observer.clone()),
        UsageOwner::Methods,
    );
    (budget, observer)
}

fn array_transaction_workspace(
    report: &ClassSourceReport,
) -> jarde_java::class_unit::ClassRecoveryWorkspace {
    let field = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"VALUE")
        .expect("the transaction fixture declares VALUE");
    assert_eq!(
        field.declaration.as_deref(),
        Some("static final int VALUE = 7")
    );
    jarde_java::class_unit::ClassRecoveryWorkspace {
        integer_constant_candidates: vec![jarde_java::class_unit::IntegerConstantCandidate {
            field: field.item.identity.clone(),
            index: field.item.index,
            name: "VALUE".to_owned(),
            value: 7,
        }],
        generic_return_candidates: Default::default(),
        generic_method_body_proofs: Default::default(),
        generic_signature_dispositions: Default::default(),
        nested_enum_group: None,
        generic_header: None,
        sealed_base: None,
        non_sealed: false,
        folded_record: None,
        enum_switch_table_sites: Vec::new(),
    }
}

type TwoMemberMethodAst = (
    PhysicalMethodId,
    jarde_java::report::ClassSourceMethodAst,
    Option<jarde_java::report::GenericConstructorCandidate>,
    Option<jarde_java::report::AnonymousAllocationScan>,
);

fn two_member_sample() -> (
    ClassSourceReport,
    jarde_java::class_unit::ClassRecoveryWorkspace,
    Vec<TwoMemberMethodAst>,
) {
    let bytes = compiled(
        "IntegerGroupTxn",
        "class IntegerGroupTxn { static final int VALUE=7; static int[] first(){return new int[]{7};} static int[] second(){return new int[]{7};} }",
    );
    let mut budget = task_budget(&[]).unwrap();
    let (mut report, snapshot, environment) =
        source_with_snapshot(&bytes, "IntegerGroupTxn", &mut budget);
    assert_eq!(report.integer_constant_projections.len(), 2);
    let workspace = array_transaction_workspace(&report);
    let names: Vec<_> = workspace
        .integer_constant_candidates
        .iter()
        .map(|x| jarde_java::report::IntegerConstantName {
            name: x.name.clone(),
            value: x.value,
        })
        .collect();
    let mut asts = Vec::new();
    for method in &mut report.methods {
        if !method.item.descriptor.raw().0.ends_with(b")[I") {
            continue;
        }
        let ast = ast_for_method(&snapshot, &environment, &method.item.identity, &mut budget);
        let (_, _, original) =
            jarde_java::class_unit::sidecars::project_class_source_integer_constants(
                &ast,
                &names,
                false,
                true,
                &mut budget,
            )
            .unwrap()
            .unwrap();
        method.text = method
            .integer_constant_projection_text(&original.unwrap())
            .unwrap();
        asts.push((method.item.identity.clone(), ast, None, None));
    }
    for projection in report.integer_constant_projections.iter().rev() {
        assert_eq!(&report.text[projection.start..projection.end], "VALUE");
        report
            .text
            .replace_range(projection.start..projection.end, "7");
    }
    report.integer_constant_projections.clear();
    report.class_map = ClassSourceMap::default();
    assert_eq!(asts.len(), 2);
    assert!(report.text.contains("new int[]{7}"));
    assert!(report.class_map.records().is_empty());
    (report, workspace, asts)
}

#[test]
fn bx_late_root_conflict_keeps_the_whole_report_unchanged() {
    let (mut report, workspace, asts) = two_member_sample();
    let second = report
        .methods
        .iter_mut()
        .find(|m| m.item.name.raw().0 == b"second")
        .unwrap();
    let at = second.text.find('\n').unwrap() + 1;
    second.text.insert_str(at, "        // competing body\n");
    let before = serde_json::to_value(&report).unwrap();
    let mut budget = task_budget(&[]).unwrap();
    project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut report,
        &workspace,
        &asts,
        &mut budget,
    )
    .unwrap();
    assert!(
        budget.usage().output_bytes > 0,
        "first member was really emitted"
    );
    assert_eq!(serde_json::to_value(&report).unwrap(), before);
    println!(
        "BX_LATE_CONFLICT output_bytes={}",
        budget.usage().output_bytes
    );
}

#[test]
fn bx_late_output_and_cancel_keep_the_whole_report_unchanged() {
    let (original, workspace, asts) = two_member_sample();
    let before = serde_json::to_value(&original).unwrap();
    let mut control = original.clone();
    let (mut wide, charges) = counted_budget(usize::MAX);
    project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut control,
        &workspace,
        &asts,
        &mut wide,
    )
    .unwrap();
    assert_eq!(control.integer_constant_projections.len(), 2);
    assert!(control.text.contains("new int[]{VALUE}"));
    let completed = serde_json::to_value(&control).unwrap();
    project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut control,
        &workspace,
        &asts,
        &mut task_budget(&[]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&control).unwrap(),
        completed,
        "a repeated request cannot overwrite nonphysical replay"
    );
    let mut limits = wide.limits().clone();
    limits.output_bytes = wide.usage().output_bytes - 1;
    let mut limited = Budget::new(limits);
    let mut report = original.clone();
    let error = project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut report,
        &workspace,
        &asts,
        &mut limited,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::BudgetExceeded {
            dimension: jarde_reader::budget::BudgetDimension::OutputBytes,
            ..
        }
    ));
    assert!(limited.usage().output_bytes > 0);
    assert_eq!(serde_json::to_value(&report).unwrap(), before);
    let count = charges.count.load(Ordering::SeqCst);
    assert!(count > 3);
    let (mut cancelled, observer) = counted_budget(count - 1);
    let mut report = original;
    let error = project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut report,
        &workspace,
        &asts,
        &mut cancelled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Cancelled { .. }));
    assert_eq!(
        cancelled.usage().output_bytes,
        wide.usage().output_bytes,
        "cancel occurs after class emission was fully paid"
    );
    assert_eq!(observer.count.load(Ordering::SeqCst), count - 1);
    assert_eq!(serde_json::to_value(&report).unwrap(), before);
    println!(
        "BX_LATE_STOP wide_output={} stopped_output={} cap={} charges={} cancel_at={}",
        wide.usage().output_bytes,
        limited.usage().output_bytes,
        wide.usage().output_bytes - 1,
        count,
        count - 1
    );
}

#[test]
fn bx_repeated_switch_span_keeps_the_method_physical() {
    let bytes = compiled(
        "RepeatedConstantSpan",
        "class RepeatedConstantSpan { static final int VALUE=3294; static int f(int x){switch(x){case 1:return 3294;case 2:return 3294;default:return 0;}} }",
    );
    let mut budget = task_budget(&[]).unwrap();
    let (report, snapshot, environment) =
        source_with_snapshot(&bytes, "RepeatedConstantSpan", &mut budget);
    let method = report
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"f")
        .unwrap();
    let ast = ast_for_method(&snapshot, &environment, &method.item.identity, &mut budget);
    let names = [jarde_java::report::IntegerConstantName {
        name: "VALUE".into(),
        value: 3294,
    }];
    let (body, uses, _) = jarde_java::class_unit::sidecars::project_class_source_integer_constants(
        &ast,
        &names,
        true,
        false,
        &mut budget,
    )
    .unwrap()
    .unwrap();
    assert_eq!(uses.len(), 2);
    assert_eq!(body.matches("return VALUE;").count(), 2);
    assert!(!method.text.contains("return VALUE;"));
    assert!(report.integer_constant_projections.is_empty());
}

type GroupEntrySnapshot = (ClassSourceReport, Option<(u64, [u64; 6])>);

thread_local! {
    static GROUP_CONTROL: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    static GROUP_ENTRY: RefCell<Option<GroupEntrySnapshot>> = const { RefCell::new(None) };
}
fn actual_starts() -> Option<(u64, [u64; 6])> {
    #[cfg(feature = "test-support")]
    {
        Some((
            jarde_reader::observation::snapshot().body_decode_attempts,
            jarde_jvm::observation::snapshot().starts,
        ))
    }
    #[cfg(not(feature = "test-support"))]
    {
        None
    }
}
pub(super) fn at_group_boundary(report: &ClassSourceReport, budget: &mut Budget) {
    let Some(mode) = GROUP_CONTROL.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    GROUP_ENTRY.with(|slot| *slot.borrow_mut() = Some((report.clone(), actual_starts())));
    let mut limits = budget.limits().clone();
    match mode {
        "output" => limits.output_bytes = 0,
        "steps" => limits.analysis_steps = 0,
        "elapsed" => limits.elapsed_millis = 0,
        "cancel" => {}
        _ => panic!("unknown control"),
    }
    let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
    let mut ledger = OperationLedger::new(&entry);
    if mode == "cancel" {
        ledger = ledger.with_observer(Arc::new(GroupCharges {
            count: AtomicUsize::new(0),
            cancel_at: 1,
            token: budget.cancellation_token(),
        }));
    }
    budget.with_ledger(ledger, UsageOwner::Methods);
}

#[cfg(feature = "test-support")]
#[test]
fn bx_public_stop_preserves_prefix_and_actual_body_and_ir_starts() {
    let bytes = compiled(
        "IntegerPublicStop",
        "class IntegerPublicStop { static final int VALUE=7; static int[] first(){return new int[]{7};} static int[] second(){return new int[]{7};} }",
    );
    for mode in ["steps", "output", "cancel", "elapsed"] {
        GROUP_CONTROL.with(|slot| *slot.borrow_mut() = Some(mode));
        let report = source(&bytes, "IntegerPublicStop", &mut task_budget(&[]).unwrap());
        GROUP_CONTROL.with(|slot| assert!(slot.borrow().is_none()));
        let (before, starts) = GROUP_ENTRY.with(|slot| slot.borrow_mut().take().unwrap());
        assert!(starts.is_some());
        assert_eq!(
            actual_starts(),
            starts,
            "{mode}: no actual decode or IR stage entry after boundary"
        );
        assert_eq!(report.methods, before.methods);
        assert_eq!(report.fields, before.fields);
        assert_eq!(report.text, before.text);
        assert_eq!(
            report.integer_constant_projections,
            before.integer_constant_projections
        );
        assert_eq!(
            serde_json::to_value(&report.projection_inputs).unwrap(),
            serde_json::to_value(&before.projection_inputs).unwrap()
        );
        assert!(!matches!(
            report.execution,
            ExecutionReport::Complete { .. }
        ));
        if mode == "cancel" {
            assert!(matches!(
                report.execution,
                ExecutionReport::Cancelled { .. }
            ));
        }
        let execution = match &report.execution {
            ExecutionReport::Partial { reason, .. } | ExecutionReport::Failed { reason, .. } => {
                serde_json::to_value(reason).unwrap()
            }
            ExecutionReport::Cancelled { .. } => serde_json::json!({"kind":"cancelled"}),
            _ => unreachable!(),
        };
        println!(
            "BX_PUBLIC_STOP {}",
            serde_json::json!({"mode":mode,"execution":execution,"methods":report.methods.len(),"body_decode_delta":0,"ir_starts_delta":[0,0,0,0,0,0],"diagnostic_codes":report.diagnostics.iter().map(|d|d.code.as_str()).collect::<Vec<_>>()})
        );
    }
}

#[test]
fn fixed_switch_names_keep_physical_keys_returns_and_origins() {
    let report = source(FIXED, "IntegerSwitchAudit", &mut task_budget(&[]).unwrap());
    assert!(report.text.contains("case LOW:"));
    assert!(report.text.contains("return HIGH;"));
    assert!(report.text.contains("case 4:"));
    assert!(report.text.contains("return 20;"));
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"labelConstant")
        .unwrap();
    let class_source::ClassSourceOutcome::Recovered {
        report: physical, ..
    } = &method.outcome
    else {
        panic!()
    };
    assert!(physical.text.contains("case 2748:"));
    assert!(physical.text.contains("return 3294;"));
    assert_eq!(report.integer_constant_projections.len(), 2);
    for (entry, name, bci) in [
        (&report.integer_constant_projections[0], "LOW", 1),
        (&report.integer_constant_projections[1], "HIGH", 20),
    ] {
        assert_eq!(&report.text[entry.start..entry.end], name);
        assert!(entry.anchors.iter().any(|anchor| matches!(
            anchor,
            class_source::MemberFamilyPhysicalAnchor::Field { .. }
        )));
        assert!(entry.anchors.iter().any(|anchor| matches!(anchor, class_source::MemberFamilyPhysicalAnchor::MethodPoint { bci: at, .. } if *at == bci)));
    }
}

#[test]
fn independent_commit_kept_when_integer_name_slot_is_already_written() {
    let mut budget = task_budget(&[]).unwrap();
    let (mut report, snapshot, environment) =
        source_with_snapshot(FIXED, "IntegerSwitchAudit", &mut budget);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"labelConstant")
        .expect("labelConstant");
    let identity = method.item.identity.clone();
    let index = method.item.index;
    let ast = ast_for_method(&snapshot, &environment, &identity, &mut budget);
    let mut candidates = Vec::new();
    for field in &report.fields {
        let Some(declaration) = field.declaration.as_deref() else {
            continue;
        };
        let Some((head, value)) = declaration.rsplit_once(" = ") else {
            continue;
        };
        let Ok(value) = value.parse::<i32>() else {
            continue;
        };
        let Some(name) = head.rsplit(' ').next() else {
            continue;
        };
        candidates.push(jarde_java::class_unit::IntegerConstantCandidate {
            field: field.item.identity.clone(),
            index: field.item.index,
            name: name.to_owned(),
            value,
        });
    }
    let keep =
        jarde_java::class_unit::channels::source_proof::unique_integer_constant_candidate_mask(
            report
                .fields
                .iter()
                .map(|field| field.item.name.raw().0.as_slice()),
            candidates
                .iter()
                .map(|candidate| (candidate.raw_name(), candidate.value)),
        );
    let mut kept = 0;
    candidates.retain(|_| {
        let decision = keep[kept];
        kept += 1;
        decision
    });
    assert!(candidates.iter().any(|candidate| candidate.name == "LOW"));
    assert!(candidates.iter().any(|candidate| candidate.name == "HIGH"));
    let workspace = jarde_java::class_unit::ClassRecoveryWorkspace {
        integer_constant_candidates: candidates,
        generic_return_candidates: Default::default(),
        generic_method_body_proofs: Default::default(),
        generic_signature_dispositions: Default::default(),
        nested_enum_group: None,
        generic_header: None,
        sealed_base: None,
        non_sealed: false,
        folded_record: None,
        enum_switch_table_sites: Vec::new(),
    };
    let asts = [(identity.clone(), ast, None, None)];
    let body = Slot::MethodBody {
        id: identity.clone(),
        index,
    };
    let mut plan = ClassModificationPlan::new();
    // A bare body write is not a refusal: this projection composes over it with
    // `FoldRespellEmission`. Preserving that slot's spelling is what the ledger refuses.
    plan.commit(CandidatePlan {
        channel: ProjectionKind::MemberFamily,
        primary: Declaration::Method {
            id: identity.clone(),
            index,
        },
        uses: RelatedUses::NoAffectedUses,
        effects: Vec::new(),
        dependencies: vec![Dependency::SourceSpellingPreserved(body.clone())],
        edits: vec![Edit::Write {
            slot: body,
            payload: (),
            compose: None,
            origins: Vec::new(),
        }],
        placement: Placement::MemberSlots,
        require_closed_uses: false,
    })
    .expect("the independent method body commits before integer names");
    plan.ensure_text_bound(&report.text);
    assert_eq!(plan.text(), Some(report.text.as_str()));
    let before_text = report.text.clone();
    let before_committed = plan.committed().to_vec();
    assert_eq!(before_committed.len(), 1);
    project_class_source_integer_constant_names(
        &mut plan,
        &mut report,
        &workspace,
        &asts,
        &mut budget,
    )
    .unwrap();
    assert_eq!(report.text, before_text);
    assert_eq!(plan.committed(), before_committed.as_slice());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "class_projection_conflict"),
        "refused integer constant names must record a conflict diagnostic: {:?}",
        report.diagnostics
    );
    assert!(matches!(
        report.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::Unsupported { code },
            ..
        } if code == "independent_commit_kept"
    ));
}

const REFUSED_ROOT: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-11/cf12-upstream-java-root-v1/harness-v3-java/capture/TestSwitchLabels.test/input/TestSwitchLabels$TestCls.class"
);
const REFUSED_CHILD: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-11/cf12-upstream-java-root-v1/harness-v3-java/capture/TestSwitchLabels.test/input/TestSwitchLabels$TestCls$Inner.class"
);

#[test]
fn refused_root_without_child_keeps_same_class_integer_constant_names() {
    let report = source(
        REFUSED_ROOT,
        "jadx/tests/integration/switches/TestSwitchLabels$TestCls",
        &mut task_budget(&[]).unwrap(),
    );

    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(matches!(
        &report.member_family,
        class_source::ClassSourceMemberFamily::Refused { child: None, .. }
    ));
    assert!(matches!(
        report.nested_enum_family,
        class_source::ClassSourceNestedEnumFamily::Absent
    ));
    assert!(matches!(
        report.nested_annotation_family,
        class_source::ClassSourceNestedAnnotationFamily::Absent
    ));
    assert!(matches!(
        report.anonymous_interface_projection,
        class_source::ClassSourceAnonymousInterfaceProjection::Absent
    ));

    assert!(report.text.contains("case CONST_ABC:"));
    assert!(report.text.contains("return CONST_CDE;"));
    assert!(!report.text.contains("class Inner"));

    let method = report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == b"f1" && method.item.descriptor.raw().0 == b"(I)I"
        })
        .expect("the frozen root declares physical f1(I)I");
    let class_source::ClassSourceOutcome::Recovered {
        report: physical, ..
    } = &method.outcome
    else {
        panic!("f1(I)I must retain its physical recovery report");
    };
    assert!(physical.text.contains("case 2748:"));
    assert!(physical.text.contains("return 3294;"));

    let abc_field = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"CONST_ABC")
        .expect("the candidate is a real root field");
    let cde_field = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"CONST_CDE")
        .expect("the candidate is a real root field");
    assert_eq!(
        abc_field.declaration.as_deref(),
        Some("public static final int CONST_ABC = 2748")
    );
    assert_eq!(
        cde_field.declaration.as_deref(),
        Some("public static final int CONST_CDE = 3294")
    );

    let mut method_projections = report
        .integer_constant_projections
        .iter()
        .filter(|projection| {
            projection.anchors.iter().any(|anchor| {
                matches!(
                    anchor,
                    class_source::MemberFamilyPhysicalAnchor::MethodPoint { method: owner, .. }
                        if owner == &method.item.identity
                )
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(method_projections.len(), 2);
    method_projections.sort_by_key(|projection| {
        projection
            .anchors
            .iter()
            .find_map(|anchor| match anchor {
                class_source::MemberFamilyPhysicalAnchor::MethodPoint { method: owner, bci }
                    if owner == &method.item.identity =>
                {
                    Some(*bci)
                }
                _ => None,
            })
            .expect("each projection has its f1(I)I anchor")
    });
    for (projection, name, field, bci) in [
        (&method_projections[0], "CONST_ABC", abc_field, 1),
        (&method_projections[1], "CONST_CDE", cde_field, 20),
    ] {
        assert_eq!(
            projection.kind,
            class_source::MemberFamilyDerivedKind::IntegerConstantName
        );
        assert_eq!(
            report.text.get(projection.start..projection.end),
            Some(name)
        );
        assert_eq!(
            projection.anchors,
            vec![
                class_source::MemberFamilyPhysicalAnchor::Field {
                    field: field.item.identity.clone(),
                    index: field.item.index,
                },
                class_source::MemberFamilyPhysicalAnchor::MethodPoint {
                    method: method.item.identity.clone(),
                    bci,
                },
            ]
        );
    }

    // Independently selected frozen child: only its own physical field may
    // name the case. The outer class bytes are absent from this single-class
    // input, so the outer CONST_ABC cannot name the numeric return value.
    let child = source(
        REFUSED_CHILD,
        "jadx/tests/integration/switches/TestSwitchLabels$TestCls$Inner",
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(child.execution, ExecutionReport::Complete { .. }));
    assert!(matches!(
        &child.member_family,
        class_source::ClassSourceMemberFamily::Refused { child: None, .. }
    ));
    assert!(matches!(
        child.nested_enum_family,
        class_source::ClassSourceNestedEnumFamily::Absent
    ));
    assert!(matches!(
        child.nested_annotation_family,
        class_source::ClassSourceNestedAnnotationFamily::Absent
    ));
    assert!(matches!(
        child.anonymous_interface_projection,
        class_source::ClassSourceAnonymousInterfaceProjection::Absent
    ));
    assert!(child.text.contains("case CONST_CDE_PRIVATE:"));
    assert!(child.text.contains("return 2748;"));
    assert!(!child.text.contains("CONST_ABC"));
    assert!(
        child
            .fields
            .iter()
            .all(|field| field.item.name.raw().0 != b"CONST_ABC")
    );

    let child_method = child
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == b"f1" && method.item.descriptor.raw().0 == b"(I)I"
        })
        .expect("the frozen child declares physical f1(I)I");
    let class_source::ClassSourceOutcome::Recovered {
        report: child_physical,
        ..
    } = &child_method.outcome
    else {
        panic!("child f1(I)I must retain its physical recovery report");
    };
    assert!(child_physical.text.contains("case 3294:"));
    assert!(child_physical.text.contains("return 2748;"));

    let child_field = child
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"CONST_CDE_PRIVATE")
        .expect("the candidate is a real child field");
    assert_eq!(
        child_field.declaration.as_deref(),
        Some("private static final int CONST_CDE_PRIVATE = 3294")
    );

    let child_projections: Vec<_> = child
        .integer_constant_projections
        .iter()
        .filter(|projection| {
            projection.anchors.iter().any(|anchor| {
                matches!(
                    anchor,
                    class_source::MemberFamilyPhysicalAnchor::MethodPoint { method: owner, .. }
                        if owner == &child_method.item.identity
                )
            })
        })
        .collect();
    let [child_projection] = child_projections.as_slice() else {
        panic!("the child f1(I)I has one derived case-name projection");
    };
    assert_eq!(
        child_projection.kind,
        class_source::MemberFamilyDerivedKind::IntegerConstantName
    );
    assert_eq!(
        child.text.get(child_projection.start..child_projection.end),
        Some("CONST_CDE_PRIVATE")
    );
    assert_eq!(
        child_projection.anchors,
        vec![
            class_source::MemberFamilyPhysicalAnchor::Field {
                field: child_field.item.identity.clone(),
                index: child_field.item.index,
            },
            class_source::MemberFamilyPhysicalAnchor::MethodPoint {
                method: child_method.item.identity.clone(),
                bci: 1,
            },
        ]
    );
}

#[test]
fn direct_integer_return_names_independently_of_a_numeric_case_key() {
    let bytes = compiled(
        "ReturnOnly",
        "class ReturnOnly { static final int HIGH=3294; static int f(int x){switch(x){case 1:return HIGH;default:return 0;}} }",
    );
    let report = source(&bytes, "ReturnOnly", &mut task_budget(&[]).unwrap());
    assert!(report.text.contains("case 1:"));
    assert!(report.text.contains("return HIGH;"));
    assert!(!report.text.contains("case HIGH:"));
    let [name] = report.integer_constant_projections.as_slice() else {
        panic!("one direct return name expected");
    };
    assert_eq!(&report.text[name.start..name.end], "HIGH");
    assert!(name.anchors.iter().any(|anchor| matches!(
        anchor,
        class_source::MemberFamilyPhysicalAnchor::Field { .. }
    )));
    assert!(name.anchors.iter().any(|anchor| matches!(
        anchor,
        class_source::MemberFamilyPhysicalAnchor::MethodPoint { .. }
    )));
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"f")
        .unwrap();
    let class_source::ClassSourceOutcome::Recovered {
        report: physical, ..
    } = &method.outcome
    else {
        panic!()
    };
    assert!(physical.text.contains("case 1:"));
    assert!(physical.text.contains("return 3294;"));
}

#[test]
fn direct_int_array_names_have_exact_leaf_spans_and_keep_switch_projection() {
    let bytes = compiled(
        "ArrayConstantNames",
        "class ArrayConstantNames { static final int VALUE=7; static int[] values(){return new int[]{7,7,8};} static int pick(int x){switch(x){case 7:return 9;default:return 0;}} }",
    );
    let report = source(&bytes, "ArrayConstantNames", &mut task_budget(&[]).unwrap());
    assert!(report.text.contains("new int[]{VALUE, VALUE, 8}"));
    assert!(report.text.contains("case VALUE:"));
    let values = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"values")
        .unwrap();
    let array_names: Vec<_> = report
        .integer_constant_projections
        .iter()
        .filter(|projection| {
            projection.anchors.iter().any(|anchor| {
                matches!(
                    anchor,
                    class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, .. }
                        if method == &values.item.identity
                )
            })
        })
        .collect();
    assert_eq!(array_names.len(), 2);
    let mut bcis = Vec::new();
    let mut ranges = Vec::new();
    for projection in array_names {
        assert_eq!(&report.text[projection.start..projection.end], "VALUE");
        assert!(projection.anchors.iter().any(|anchor| matches!(
            anchor,
            class_source::MemberFamilyPhysicalAnchor::Field { .. }
        )));
        let class_source::MemberFamilyPhysicalAnchor::MethodPoint { bci, .. } = projection
            .anchors
            .iter()
            .find(|anchor| {
                matches!(
                    anchor,
                    class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, .. }
                        if method == &values.item.identity
                )
            })
            .unwrap()
        else {
            unreachable!()
        };
        bcis.push(*bci);
        ranges.push((projection.start, projection.end));
    }
    bcis.sort_unstable();
    bcis.dedup();
    assert_eq!(bcis.len(), 2);
    ranges.sort_unstable();
    assert_ne!(ranges[0], ranges[1]);
    let class_source::ClassSourceOutcome::Recovered {
        report: physical, ..
    } = &values.outcome
    else {
        panic!()
    };
    assert!(physical.text.contains("new int[]{7, 7, 8}"));
}

#[test]
fn direct_array_names_reject_unsupported_shapes_shadowing_duplicates_and_accept_assert_body() {
    let unsupported = compiled(
        "ArrayUnsupported",
        "class ArrayUnsupported { static final int VALUE=7; static int[][] nested(){return new int[][]{{7}};} static int[] value(){return new int[]{make()};} static int make(){return 7;} }",
    );
    let report = source(
        &unsupported,
        "ArrayUnsupported",
        &mut task_budget(&[]).unwrap(),
    );
    let value = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"value")
        .unwrap();
    assert!(!value.text.contains("VALUE"));
    assert!(report.integer_constant_projections.is_empty());

    let shadowed = compiled(
        "ArrayShadow",
        "class ArrayShadow { static final int VALUE=7; static int[] value(int VALUE){return new int[]{7};} static int[] local(){int VALUE=8; return new int[]{7};} }",
    );
    let report = source(&shadowed, "ArrayShadow", &mut task_budget(&[]).unwrap());
    let value = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"value")
        .unwrap();
    assert!(value.text.contains("new int[]{7}"));
    assert!(report.integer_constant_projections.is_empty());

    let duplicate = compiled(
        "ArrayDuplicate",
        "class ArrayDuplicate { static final int VALUE=7; static final int OTHER=7; static int[] value(){return new int[]{7};} }",
    );
    let report = source(&duplicate, "ArrayDuplicate", &mut task_budget(&[]).unwrap());
    let value = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"value")
        .unwrap();
    assert!(value.text.contains("new int[]{7}"));
    assert!(report.integer_constant_projections.is_empty());

    let prior = compiled(
        "ArrayPriorProjection",
        "class ArrayPriorProjection { static final int VALUE=7; static int[] value(boolean ok){ assert ok; return new int[]{7}; } }",
    );
    let report = source(
        &prior,
        "ArrayPriorProjection",
        &mut task_budget(&[]).unwrap(),
    );
    let value = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"value")
        .unwrap();
    assert!(
        value
            .text
            .contains("ArrayPriorProjection.$assertionsDisabled")
    );
    assert!(value.text.contains("if (!ok)"));
    assert!(value.text.contains("throw new java.lang.AssertionError()"));
    assert!(value.text.contains("return new int[]{VALUE};"));
    let value_projections: Vec<_> = report
        .integer_constant_projections
        .iter()
        .filter(|projection| {
            projection.anchors.iter().any(|anchor| {
                matches!(
                    anchor,
                    class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, .. }
                        if method == &value.item.identity
                )
            })
        })
        .collect();
    assert_eq!(
        value_projections.len(),
        1,
        "PriorAssert method text: {:?}; method projections: {:?}",
        value.text,
        value_projections
    );
    let projection = value_projections[0];
    assert_eq!(
        projection.kind,
        class_source::MemberFamilyDerivedKind::IntegerConstantName
    );
    assert_eq!(
        report.text.get(projection.start..projection.end),
        Some("VALUE")
    );
    let value_field = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"VALUE")
        .expect("the fixture declares VALUE");
    assert!(projection.anchors.iter().any(|anchor| matches!(
        anchor,
        class_source::MemberFamilyPhysicalAnchor::Field { field, index }
            if field == &value_field.item.identity && *index == value_field.item.index
    )));
    assert!(projection.anchors.iter().any(|anchor| matches!(
        anchor,
        class_source::MemberFamilyPhysicalAnchor::MethodPoint { method, bci: 23 }
            if method == &value.item.identity
    )));
    let class_source::ClassSourceOutcome::Recovered {
        report: physical, ..
    } = &value.outcome
    else {
        panic!("PriorAssert physical method must retain its recovery report");
    };
    assert!(
        physical.text.contains("return new int[]{7};"),
        "physical recovery text: {:?}",
        physical.text
    );
}

#[test]
fn staged_same_method_text_is_not_overwritten_after_a_valid_replay() {
    let bytes = compiled(
        "ArrayStagedTarget",
        "class ArrayStagedTarget { static final int VALUE=7; static int[] values(){return new int[]{7};} }",
    );
    let mut budget = task_budget(&[]).unwrap();
    let (mut baseline, snapshot, environment) =
        source_with_snapshot(&bytes, "ArrayStagedTarget", &mut budget);
    let method_index = baseline
        .methods
        .iter()
        .position(|method| method.item.name.raw().0 == b"values")
        .unwrap();
    let identity = baseline.methods[method_index].item.identity.clone();
    let ast = ast_for_method(&snapshot, &environment, &identity, &mut budget);
    let workspace = array_transaction_workspace(&baseline);
    let names: Vec<_> = workspace
        .integer_constant_candidates
        .iter()
        .map(|candidate| jarde_java::report::IntegerConstantName {
            value: candidate.value,
            name: candidate.name.clone(),
        })
        .collect();
    let (_, uses, original_body) =
        jarde_java::class_unit::sidecars::project_class_source_integer_constants(
            &ast,
            &names,
            false,
            true,
            &mut budget,
        )
        .unwrap()
        .expect("the fixture has an admitted direct int-array leaf");
    assert!(uses.iter().any(|use_site| use_site.body_range.is_some()));
    let original_body = original_body.expect("the adapter supplies the physical AST replay");
    let physical_method_text = baseline.methods[method_index]
        .integer_constant_projection_text(&original_body)
        .expect("the ordinary method envelope accepts its replayed body");
    let projected_method_text = baseline.methods[method_index].text.clone();
    assert_ne!(physical_method_text, projected_method_text);
    assert_eq!(
        baseline.methods[method_index]
            .integer_constant_projection_text(&original_body)
            .as_deref(),
        Some(physical_method_text.as_str())
    );

    // Reconstitute the pre-array-projection report from the physical AST body and the exact
    // spans the successful baseline projection published.
    for projection in baseline.integer_constant_projections.iter().rev() {
        assert_eq!(
            baseline.text.get(projection.start..projection.end),
            Some("VALUE")
        );
        baseline
            .text
            .replace_range(projection.start..projection.end, "7");
    }
    baseline.methods[method_index].text = physical_method_text.clone();
    baseline.integer_constant_projections.clear();
    baseline.class_map = ClassSourceMap::default();
    assert!(baseline.text.contains("new int[]{7}"));
    assert!(!baseline.text.contains("new int[]{VALUE}"));
    assert!(baseline.class_map.records().is_empty());

    // With no earlier member_text, the exact same AST and body pass the adapter's replay gate
    // and produce the known valid name projection.
    let mut control = baseline.clone();
    let asts = [(identity.clone(), ast.clone(), None, None)];
    project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut control,
        &workspace,
        &asts,
        &mut budget,
    )
    .unwrap();
    assert!(control.text.contains("new int[]{VALUE}"));
    assert_eq!(control.integer_constant_projections.len(), 1);

    // Seed a real same-method text-only input with the member index and text from this report.
    // If the staged-target guard were removed, the control above shows this call would project.
    baseline
        .projection_inputs
        .member_texts
        .push(class_source::ClassSourceProjectedMemberText {
            member: baseline.methods[method_index].item.index,
            text: baseline.methods[method_index].text.clone(),
            emission: None,
        });
    let before_text = baseline.text.clone();
    let before_method_text = baseline.methods[method_index].text.clone();
    let before_projections = baseline.integer_constant_projections.clone();
    project_class_source_integer_constant_names(
        &mut ClassModificationPlan::new(),
        &mut baseline,
        &workspace,
        &asts,
        &mut budget,
    )
    .unwrap();
    assert_eq!(baseline.text, before_text);
    assert_eq!(baseline.methods[method_index].text, before_method_text);
    assert_eq!(baseline.integer_constant_projections, before_projections);
}

#[test]
fn case_and_return_candidates_are_independent_with_narrow_refusals() {
    let variants = [
        (
            "Duplicate",
            "static final int LOW=2748, OTHER=2748, HIGH=3294; static int f(int x){switch(x){case 2748:return HIGH;default:return 0;}}",
            false,
            true,
        ),
        (
            "Shadow",
            "static final int LOW=2748, HIGH=3294; static int f(int LOW){switch(LOW){case 2748:return HIGH;default:return 0;}}",
            false,
            true,
        ),
        (
            "ShadowReturn",
            "static final int LOW=2748, HIGH=3294; static int f(int HIGH,int x){switch(x){case LOW:return 3294;default:return 0;}}",
            true,
            false,
        ),
        (
            "Mutable",
            "static int LOW=2748; static final int HIGH=3294; static int f(int x){switch(x){case 2748:return HIGH;default:return 0;}}",
            false,
            true,
        ),
        (
            "WideField",
            "static final long LOW=2748L; static final int HIGH=3294; static int f(int x){switch(x){case 2748:return HIGH;default:return 0;}}",
            false,
            true,
        ),
        (
            "ClinitValue",
            "static final int LOW; static { LOW=2748; } static final int HIGH=3294; static int f(int x){switch(x){case 2748:return HIGH;default:return 0;}}",
            false,
            true,
        ),
        (
            "Indirect",
            "static final int LOW=2748, HIGH=3294; static int f(int x){switch(x){case LOW:return HIGH+1;default:return 0;}}",
            true,
            false,
        ),
        (
            "NarrowReturn",
            "static final int LOW=2748, HIGH=1; static short f(int x){switch(x){case LOW:return HIGH;default:return 0;}}",
            true,
            false,
        ),
        (
            "Character",
            "static final int LOW=65, HIGH=3294; static int f(char x){switch(x){case LOW:return HIGH;default:return 0;}}",
            false,
            false,
        ),
    ];
    for (name, body, case_named, return_named) in variants {
        let bytes = compiled(name, &format!("class {name} {{{body}}}"));
        let report = source(&bytes, name, &mut task_budget(&[]).unwrap());
        assert_eq!(report.text.contains("case LOW:"), case_named, "{name}");
        assert_eq!(report.text.contains("return HIGH;"), return_named, "{name}");
        if !case_named && !return_named {
            assert!(report.integer_constant_projections.is_empty(), "{name}");
        }
    }
    let mut invalid = compiled(
        "InvalidField",
        "class InvalidField { static final int LOW=2748; static int f(int x){switch(x){case 2748:return 1;default:return 0;}} }",
    );
    let needle = b"\x01\x00\x03LOW";
    let positions: Vec<_> = invalid
        .windows(needle.len())
        .enumerate()
        .filter_map(|(at, bytes)| (bytes == needle).then_some(at))
        .collect();
    assert_eq!(positions.len(), 1);
    invalid[positions[0] + 3..positions[0] + 6].copy_from_slice(b"for");
    let report = source(&invalid, "InvalidField", &mut task_budget(&[]).unwrap());
    assert!(!report.text.contains("case for:"));
    assert!(report.integer_constant_projections.is_empty());
}

#[test]
fn supplementary_integer_constant_name_keeps_its_raw_field_anchor() {
    let name = "𐐀LOW";
    let bytes = compiled(
        "RawConstant",
        &format!(
            "class RawConstant {{ static final int {name}=381; static int value(int x){{switch(x){{case 1:return 381;default:return 0;}}}} }}"
        ),
    );
    let report = source(&bytes, "RawConstant", &mut task_budget(&[]).unwrap());
    let field = &report.fields[0].item;
    assert_eq!(field.name.raw().0, b"\xed\xa0\x81\xed\xb0\x80LOW");
    assert!(report.text.contains(&format!("return {name};")));
    let [projection] = report.integer_constant_projections.as_slice() else {
        panic!("the integer return must publish one name projection");
    };
    assert_eq!(
        report.text.get(projection.start..projection.end),
        Some(name)
    );
    assert!(
        projection
            .anchors
            .contains(&class_source::MemberFamilyPhysicalAnchor::Field {
                field: field.identity.clone(),
                index: field.index,
            })
    );
}

#[test]
fn output_limit_or_cancellation_never_publishes_partial_name_projection() {
    let complete = source(FIXED, "IntegerSwitchAudit", &mut task_budget(&[]).unwrap());
    assert!(!complete.integer_constant_projections.is_empty());
    let mut limited = task_budget(&[]).unwrap().limits().clone();
    limited.output_bytes = complete.usage.output_bytes.saturating_sub(1);
    let report = source(FIXED, "IntegerSwitchAudit", &mut Budget::new(limited));
    assert!(report.integer_constant_projections.is_empty());
    assert!(!report.text.contains("case LOW:"));
    assert!(!matches!(
        report.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.message.contains("OutputBytes") })
    );
    assert!(report.methods.iter().any(|method| method.item.name.raw().0 == b"labelConstant"
        && matches!(&method.outcome, class_source::ClassSourceOutcome::Recovered { report, .. }
            if report.text.contains("case 2748:"))));
    let engine = Engine::new();
    let mut cancelled = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(FIXED.to_vec()), &mut cancelled)
        .unwrap();
    cancelled.cancellation_token().cancel();
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::SingleClass,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let stopped = engine.class_source(
        std::slice::from_ref(&snapshot),
        &ClassSourceRequest {
            source_target: crate::SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal("IntegerSwitchAudit"),
            },
            environment,
        },
        &mut cancelled,
    );
    match stopped {
        Ok(OperationOutcome::Performed(report)) => {
            assert!(report.integer_constant_projections.is_empty())
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Cancelled { .. }
            ));
        }
        Err(Error::Cancelled { .. }) => {}
        other => panic!("unexpected cancellation outcome: {other:?}"),
    }
}

#[test]
fn incomplete_field_table_never_proves_an_integer_name() {
    // Walk only the class-file header to corrupt the field count while preserving its pool.
    let mut bytes = FIXED.to_vec();
    let read_u16 = |bytes: &[u8], at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let pool_count = usize::from(read_u16(&bytes, 8));
    let mut at = 10;
    let mut index = 1;
    while index < pool_count {
        let tag = bytes[at];
        at += 1;
        at += match tag {
            1 => {
                let length = usize::from(read_u16(&bytes, at));
                2 + length
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => 4,
            5 | 6 => {
                index += 1;
                8
            }
            7 | 8 | 16 | 19 | 20 => 2,
            15 => 3,
            _ => panic!("unexpected constant pool tag {tag}"),
        };
        index += 1;
    }
    at += 6; // class flags, this_class and super_class
    let interfaces = usize::from(read_u16(&bytes, at));
    at += 2 + interfaces * 2;
    assert_eq!(read_u16(&bytes, at), 2);
    bytes[at + 1] = 3;
    let mut budget = task_budget(&[]).unwrap();
    let facts = class_member_facts(&bytes, &mut budget).unwrap();
    assert!(facts.stopped_at.is_some() || facts.fields.len() as u64 != facts.field_count);
    let engine = Engine::new();
    if let Ok(snapshot) = engine.open(ArtifactInput::bytes(bytes), &mut budget) {
        let environment = EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        };
        if let Ok(OperationOutcome::Performed(report)) = engine.class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: crate::SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal("IntegerSwitchAudit"),
                },
                environment,
            },
            &mut budget,
        ) {
            assert!(report.integer_constant_projections.is_empty());
        }
    }
}
