use super::*;
use jarde_reader::ledger::{OperationLedger, UsageOwner};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::cell::RefCell;
use std::io::{Cursor, Write};
pub(super) fn zip_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("the fixture entry starts");
            let mut writer = config.wrap(&mut entry);
            writer
                .write_all(data)
                .expect("the fixture entry is written");
            let (_, descriptor) = writer.finish().expect("the fixture entry closes");
            entry
                .finish(descriptor)
                .expect("the fixture entry finishes");
        }
        archive.finish().expect("the fixture archive finishes");
    }
    output.into_inner()
}

type Work = (u64, u64, u64, [u64; 6]);
struct Observation {
    case: &'static str,
    mode: &'static str,
    definition: PhysicalDefinitionId,
    target: JvmBytes,
    nth: usize,
    matched: usize,
    triggered: bool,
    requests: Vec<PhysicalMethodId>,
    prefix: Option<(String, serde_json::Value)>,
    selected: bool,
    raw: Option<serde_json::Value>,
    raw_error: Option<serde_json::Value>,
    consumed: Vec<serde_json::Value>,
    stopped: Option<Work>,
}
thread_local! {static OBSERVED:RefCell<Option<Observation>>=const{RefCell::new(None)};}
fn work() -> Option<Work> {
    #[cfg(feature = "test-support")]
    {
        let r = jarde_reader::observation::snapshot();
        Some((
            r.read_attempts,
            r.read_bytes,
            r.body_decode_attempts,
            jarde_jvm::observation::snapshot().starts,
        ))
    }
    #[cfg(not(feature = "test-support"))]
    {
        None
    }
}
fn delta(a: Option<Work>, b: Option<Work>) -> Option<Work> {
    a.zip(b).map(|(a, b)| {
        (
            b.0 - a.0,
            b.1 - a.1,
            b.2 - a.2,
            std::array::from_fn(|i| b.3[i] - a.3[i]),
        )
    })
}
pub(super) fn prefix(stage: &str, root: &ClassSourceReport, target: Option<&JvmBytes>) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        let wanted = if o.case.starts_with("double") {
            stage == "double" && target == Some(&o.target)
        } else if o.case == "member" {
            stage == "member"
        } else if o.case == "instance" {
            stage == "instance"
        } else {
            stage == "anonymous"
        };
        if wanted && !o.triggered {
            o.prefix = Some((
                root.text.clone(),
                serde_json::to_value(&root.methods).unwrap(),
            ));
        }
    });
}
fn install(mode: &str, budget: &mut Budget) {
    let mut limits = budget.limits().clone();
    match mode {
        "analysis" | "proof-analysis" => limits.analysis_steps = 0,
        "body" => limits.method_bodies = 0,
        "elapsed" => limits.elapsed_millis = 0,
        "cancel" => budget.cancellation_token().cancel(),
        _ => return,
    };
    let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
    budget.with_ledger(OperationLedger::new(&entry), UsageOwner::Methods);
}
pub(super) fn before_ir(id: &PhysicalMethodId, budget: &mut Budget) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        o.requests.push(id.clone());
        o.selected = false;
        if id.owner == o.definition {
            o.matched += 1;
            if o.matched == o.nth {
                o.selected = true;
                o.triggered = true;
                if !matches!(o.mode, "none" | "proof-analysis") {
                    install(o.mode, budget);
                }
            }
        }
    });
}
pub(super) fn after_ir(analysis: &jarde_jvm::method_ir::MethodIrAnalysis, budget: &mut Budget) {
    OBSERVED.with(|x|{let mut x=x.borrow_mut();let Some(o)=x.as_mut() else{return;};if !o.selected{return;};o.raw=Some(serde_json::json!({"channel":"report","method":analysis.report().method,"execution":analysis.report().execution,"diagnostics":analysis.report().diagnostics}));if o.mode=="proof-analysis"{assert!(matches!(analysis.report().execution,ExecutionReport::Complete{..}));install(o.mode,budget);o.stopped=work();}else if ends_the_request(&analysis.report().execution){o.stopped=work();}});
}
fn failure(f: &DependencyProofFailure) -> serde_json::Value {
    match f {
        DependencyProofFailure::Error(e) => {
            serde_json::json!({"channel":"error","code":error_code(e),"text":e.to_string()})
        }
        DependencyProofFailure::Report {
            execution,
            diagnostics,
        } => {
            serde_json::json!({"channel":"report","execution":execution,"diagnostics":diagnostics})
        }
    }
}
pub(super) fn consumed(f: &DependencyProofFailure) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        if let Some(o) = x.as_mut()
            && o.triggered
            && o.mode != "none"
        {
            o.consumed.push(failure(f));
        }
    });
}
pub(super) fn raw_error(e: &Error) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        if o.mode == "proof-analysis" && o.stopped.is_some() && o.raw_error.is_none() {
            o.raw_error = Some(
                serde_json::json!({"channel":"error","code":error_code(e),"text":e.to_string()}),
            );
        }
    });
}
pub(super) fn fixture(case: &str) -> (Vec<u8>, &'static str, &'static str) {
    match case{
    "interface"=>(include_bytes!("../../../tests/fixtures/s1-raw-anonymous/outer-supp/input.jar").to_vec(),"p/𐐀Inner","p/𐐀Inner$1"),
    "nested"=>(include_bytes!("../../../tests/fixtures/s1-raw-anonymous/nested-root/input.jar").to_vec(),"p/𐐀Nested","p/𐐀Nested$1$1"),
    "super-capture"|"super-partition"=>(zip_of(&[(b"AnonymousSuperDispatch.class",include_bytes!("../../../tests/fixtures/proved-java-structure/anonymous-super-dispatch/AnonymousSuperDispatch.class")),(b"AnonymousSuperDispatch$1.class",include_bytes!("../../../tests/fixtures/proved-java-structure/anonymous-super-dispatch/AnonymousSuperDispatch$1.class")),(b"Base.class",include_bytes!("../../../tests/fixtures/proved-java-structure/anonymous-super-dispatch/Base.class"))]),"AnonymousSuperDispatch","AnonymousSuperDispatch$1"),
    "double-capture"|"double-partition"=>(zip_of(&[(b"DB.class",include_bytes!("../../../tests/fixtures/proved-java-structure/double-brace-capture/v8/DB.class")),(b"DB$1.class",include_bytes!("../../../tests/fixtures/proved-java-structure/double-brace-capture/v8/DB$1.class")),(b"DB$2.class",include_bytes!("../../../tests/fixtures/proved-java-structure/double-brace-capture/v8/DB$2.class"))]),"DB","DB$2"),
    "member"=>(include_bytes!("../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/named-member-family-stage1/fixture.jar").to_vec(),"NamedMemberFamilyStage1","NamedMemberFamilyStage1$Member"),
    "instance"=>(include_bytes!("../../../tests/fixtures/s1-raw-projections/bridge/input.jar").to_vec(),"N1","N1$Inner"),_=>unreachable!(),}
}
const CASES: [&str; 8] = [
    "interface",
    "nested",
    "super-capture",
    "super-partition",
    "double-capture",
    "double-partition",
    "member",
    "instance",
];
fn run(case: &'static str, mode: &'static str) -> serde_json::Value {
    let (jar, root, child) = fixture(case);
    let mut setup = task_budget(&[]).unwrap();
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(jar), &mut setup)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(root),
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
            loader: LoaderId("app".into()),
        },
    };
    let env = request
        .environment
        .build(slice::from_ref(&snapshot))
        .unwrap();
    let mut execution = ExecutionReport::Complete {
        usage: setup.usage(),
    };
    let target = JvmBytes::from_unicode(child);
    let (definition, read) = resolve_class_source_dependency_read_raw(
        slice::from_ref(&snapshot),
        &env,
        None,
        &target.0,
        ClassSourceContext::DIRECT,
        &mut execution,
        &mut setup,
    )
    .unwrap()
    .unwrap();
    let count = read
        .facts
        .methods
        .iter()
        .filter(|m| m.attributes.iter().any(|a| a.name.raw().0 == b"Code"))
        .count();
    let mut nth = if case.ends_with("partition") || case == "instance" {
        count + 1
    } else {
        1
    };
    if mode == "proof-analysis" && !case.ends_with("partition") {
        nth = if case == "instance" { 2 * count } else { count };
    }
    OBSERVED.with(|x| {
        *x.borrow_mut() = Some(Observation {
            case,
            mode,
            definition,
            target,
            nth,
            matched: 0,
            triggered: false,
            requests: Vec::new(),
            prefix: None,
            selected: false,
            raw: None,
            raw_error: None,
            consumed: Vec::new(),
            stopped: None,
        })
    });
    let mut budget = task_budget(&[]).unwrap();
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap();
    let o = OBSERVED.with(|x| x.borrow_mut().take()).unwrap();
    let OperationOutcome::Performed(report) = outcome else {
        panic!("selected physical root did not return")
    };
    assert!(
        o.triggered,
        "{case}/{mode}: reached {} of {}",
        o.matched, o.nth
    );
    let prefix_unchanged = o.prefix.as_ref().is_some_and(|(text, methods)| {
        *text == report.text && *methods == serde_json::to_value(&report.methods).unwrap()
    });
    let expected = match mode {
        "none" => matches!(report.execution, ExecutionReport::Complete { .. }),
        "cancel" => matches!(report.execution, ExecutionReport::Cancelled { .. }),
        _ => {
            matches!(report.execution,ExecutionReport::Partial{reason:TerminationReason::BudgetExceeded{dimension},..} if dimension==match mode{"body"=>jarde_reader::budget::BudgetDimension::MethodBodies,"elapsed"=>jarde_reader::budget::BudgetDimension::ElapsedMillis,_=>jarde_reader::budget::BudgetDimension::AnalysisSteps})
        }
    };
    let raw = o.raw.as_ref();
    let diag = raw
        .map(|r| r["diagnostics"].as_array().unwrap())
        .is_some_and(|ds| {
            ds.iter().all(|d| {
                report
                    .diagnostics
                    .iter()
                    .filter(|x| serde_json::to_value(*x).unwrap() == *d)
                    .count()
                    == 1
            })
        });
    let original_consumed = raw.is_some_and(|raw| {
        o.consumed
            .iter()
            .filter(|f| {
                f["channel"] == "report"
                    && f["execution"] == raw["execution"]
                    && f["diagnostics"] == raw["diagnostics"]
            })
            .count()
            == 1
    });
    let no_later_work = delta(o.stopped, work()) == Some((0, 0, 0, [0; 6]));
    let error_preserved = o
        .raw_error
        .as_ref()
        .is_some_and(|e| e["code"] == "budget_exceeded_analysis_steps");
    let passed = if mode == "none" {
        expected
    } else if mode == "proof-analysis" {
        expected && prefix_unchanged && no_later_work && error_preserved
    } else {
        expected && prefix_unchanged && no_later_work && diag && original_consumed
    };
    let record = serde_json::json!({"case":case,"mode":mode,"target_nth":o.nth,"matched":o.matched,"requests":o.requests,"raw":o.raw,"raw_error":o.raw_error,"consumed":o.consumed,"execution":report.execution,"diagnostics":report.diagnostics,"usage":report.usage,"projection":report.anonymous_interface_projection,"prefix_unchanged":prefix_unchanged,"expected_execution":expected,"diagnostics_exact_once":diag,"original_consumed_exact_once":original_consumed,"actual_after_stop":delta(o.stopped,work()),"no_later_work":no_later_work,"error_preserved":error_preserved,"passed":passed});
    println!("CE_CAPTURE_PUBLIC {}", record);
    record
}
#[test]
fn ce_public_capture_routes_reach_the_real_selected_suppliers() {
    for case in CASES {
        let r = run(case, "none");
        assert!(r["passed"].as_bool().unwrap(), "{case}");
    }
}
#[test]
#[cfg(feature = "test-support")]
fn ce_public_capture_original_reports_survive_every_consumer() {
    let mut failures = Vec::new();
    for case in CASES {
        for mode in ["analysis", "body", "cancel", "elapsed"] {
            let r = run(case, mode);
            if !r["passed"].as_bool().unwrap() {
                failures.push((case, mode));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "original report relay failures: {failures:?}"
    );
}
#[test]
#[cfg(feature = "test-support")]
fn ce_public_capture_proof_budget_errors_keep_their_dimension_and_prefix() {
    let mut failures = Vec::new();
    for case in CASES {
        let r = run(case, "proof-analysis");
        if !r["passed"].as_bool().unwrap() {
            failures.push(case);
        }
    }
    assert!(failures.is_empty(), "proof budget failures: {failures:?}");
}
