use super::*;
use jarde_query::query::{XrefCertainty, XrefOperation, XrefTarget};
use jarde_query::xref::CandidateScan;
use jarde_reader::ledger::{OperationLedger, UsageOwner};
use std::cell::RefCell;
type Work = (u64, u64, u64, [u64; 6]);
struct Observation {
    case: &'static str,
    mode: &'static str,
    definition: PhysicalDefinitionId,
    target: JvmBytes,
    active: bool,
    entries: usize,
    requests: usize,
    accepted: bool,
    mutated: bool,
    raw: Option<serde_json::Value>,
    mutant: Option<serde_json::Value>,
    consumed: Vec<serde_json::Value>,
    prefix: Option<(String, serde_json::Value)>,
    entry_work: Option<Work>,
    stopped: Option<Work>,
    path: Option<&'static str>,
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
#[cfg(feature = "test-support")]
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
fn name(path: AnonymousOwnerCensusPath) -> &'static str {
    match path {
        AnonymousOwnerCensusPath::Unwidened => "unwidened",
        AnonymousOwnerCensusPath::DirectSuperclassDirectReturn => "super-return",
        AnonymousOwnerCensusPath::DirectSuperclassDoubleBrace => "double",
    }
}
pub(super) fn prefix(stage: &str, report: &ClassSourceReport, target: Option<&JvmBytes>) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        if (o.case == "double" && stage == "double" && target == Some(&o.target))
            || (o.case != "double" && stage == "anonymous")
        {
            o.prefix = Some((
                report.text.clone(),
                serde_json::to_value(&report.methods).unwrap(),
            ));
        }
    });
}
pub(super) fn begin(
    child: &PhysicalDefinitionId,
    path: AnonymousOwnerCensusPath,
    roots: &[LoadRoot],
) -> (AnonymousOwnerCensusPath, Vec<LoadRoot>) {
    let mut result = (path, roots.to_vec());
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        o.active = child == &o.definition;
        if !o.active {
            return;
        };
        o.entries += 1;
        assert_eq!(o.entries, 1);
        o.entry_work = work();
        o.path = Some(name(path));
        if o.mode == "scope" {
            result.1 = vec![LoadRoot::External {
                id: "owner-census-observation".into(),
            }];
            o.mutated = true;
        }
        if o.mode == "unwidened" {
            result.0 = AnonymousOwnerCensusPath::Unwidened;
            o.mutated = true;
        }
    });
    result
}
fn install(mode: &str, budget: &mut Budget) {
    let mut limits = budget.limits().clone();
    match mode {
        "items" => limits.result_items = 0,
        "code" => limits.code_bytes = 0,
        "cancel" => budget.cancellation_token().cancel(),
        "elapsed" => limits.elapsed_millis = 0,
        _ => return,
    };
    let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
    budget.with_ledger(OperationLedger::new(&entry), UsageOwner::Methods);
}
pub(crate) fn before_scan(child: &PhysicalDefinitionId, budget: &mut Budget) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        if o.active && child == &o.definition {
            o.requests += 1;
            assert_eq!(o.requests, 1);
            install(o.mode, budget);
        }
    });
}
fn scan_json(scan: &CandidateScan) -> serde_json::Value {
    serde_json::json!({"channel":"report","items":scan.items,"has_more":scan.has_more,"coverage":scan.coverage,"execution":scan.execution,"diagnostics":scan.diagnostics})
}
fn error_json(error: &Error) -> serde_json::Value {
    serde_json::json!({"channel":"error","code":error_code(error),"text":error.to_string()})
}
fn failure(value: &DependencyProofFailure) -> serde_json::Value {
    match value {
        DependencyProofFailure::Error(error) => error_json(error),
        DependencyProofFailure::Report {
            execution,
            diagnostics,
        } => {
            serde_json::json!({"channel":"report","execution":execution,"diagnostics":diagnostics})
        }
    }
}
pub(crate) fn scanned(
    child: &PhysicalDefinitionId,
    mut result: Result<CandidateScan>,
) -> Result<CandidateScan> {
    OBSERVED.with(|x|{let mut x=x.borrow_mut();let Some(o)=x.as_mut()else{return;};if !o.active||child!=&o.definition{return;}
        match &mut result {
            Err(error)=>{o.raw=Some(error_json(error));if error_ends_the_request(error,&task_budget(&[]).unwrap()){o.stopped=work();}},
            Ok(scan)=>{
                o.raw=Some(scan_json(scan));if ends_the_request(&scan.execution){o.stopped=work();}
                match o.mode{
                    "more"=>{scan.has_more=true;o.mutated=true;},
                    "unknown"=>{scan.coverage.unknown_candidates+=1;o.mutated=true;},
                    "uncertain"=>{let item=scan.items.iter_mut().find(|item|item.operation==XrefOperation::New).expect("selected allocation fact");item.certainty=XrefCertainty::Unknown;o.mutated=true;},
                    "duplicate"=>{let item=scan.items.iter().find(|item|item.operation==XrefOperation::New).expect("selected allocation fact").clone();scan.items.push(item);o.mutated=true;},
                    "missing-descendant"=>{let index=scan.items.iter().position(|item|item.operation==XrefOperation::FieldDescriptor).expect("same-run descendant descriptor");scan.items.remove(index);o.mutated=true;},
                    "handle"|"special"=>{let item=scan.items.iter_mut().find(|item|matches!((&item.source.location,&item.target,item.operation),(Location::Code{method,..},XrefTarget::Symbol{value:jarde_reader::model::SymbolRef::Method{owner,..}},XrefOperation::InvokeVirtual)if method.owner==o.definition&&owner==&o.target)).expect("real inherited child-self invocation");if o.mode=="handle"{item.operation=XrefOperation::Ldc;item.consumer=Some(ConsumerKind::Constant);item.evidence.opcode=Some(0x12);}else{item.operation=XrefOperation::InvokeSpecial;item.evidence.opcode=Some(0xb7);}o.mutated=true;},
                    _=>{},
                }
                o.mutant=Some(scan_json(scan));
            }
        }
    });
    result
}
pub(super) fn accepted(child: &PhysicalDefinitionId) {
    OBSERVED.with(|x| {
        if let Some(o) = x.borrow_mut().as_mut()
            && o.active
            && child == &o.definition
        {
            o.accepted = true;
        }
    });
}
pub(super) fn consumed(value: &DependencyProofFailure) {
    OBSERVED.with(|x| {
        if let Some(o) = x.borrow_mut().as_mut()
            && o.entries > 0
            && o.stopped.is_some()
        {
            o.consumed.push(failure(value));
        }
    });
}
#[cfg(feature = "test-support")]
fn fixture(case: &str) -> (Vec<u8>, &'static str, &'static str) {
    match case {
        "super" => (
            capture_stop_consumer_tests::zip_of(&[
                (
                    b"AnonymousTopLevel.class",
                    include_bytes!(
                        "../../../tests/fixtures/proved-java-structure/anonymous-top-level/AnonymousTopLevel.class"
                    ),
                ),
                (
                    b"AnonymousTopLevel$1.class",
                    include_bytes!(
                        "../../../tests/fixtures/proved-java-structure/anonymous-top-level/AnonymousTopLevel$1.class"
                    ),
                ),
                (
                    b"Base.class",
                    include_bytes!(
                        "../../../tests/fixtures/proved-java-structure/anonymous-top-level/Base.class"
                    ),
                ),
                (
                    b"Renderer.class",
                    include_bytes!(
                        "../../../tests/fixtures/proved-java-structure/anonymous-top-level/Renderer.class"
                    ),
                ),
            ]),
            "AnonymousTopLevel",
            "AnonymousTopLevel$1",
        ),
        "interface" => capture_stop_consumer_tests::fixture("interface"),
        "double" => capture_stop_consumer_tests::fixture("double-capture"),
        "nested-parent" => {
            let (jar, root, _) = capture_stop_consumer_tests::fixture("nested");
            (jar, root, "p/𐐀Nested$1")
        }
        "nested-child" => capture_stop_consumer_tests::fixture("nested"),
        _ => unreachable!(),
    }
}
#[cfg(feature = "test-support")]
const CASES: [&str; 5] = [
    "interface",
    "nested-parent",
    "nested-child",
    "super",
    "double",
];
#[cfg(feature = "test-support")]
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
    let (definition, _) = resolve_class_source_dependency_read_raw(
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
    OBSERVED.with(|x| {
        *x.borrow_mut() = Some(Observation {
            case,
            mode,
            definition,
            target,
            active: false,
            entries: 0,
            requests: 0,
            accepted: false,
            mutated: false,
            raw: None,
            mutant: None,
            consumed: Vec::new(),
            prefix: None,
            entry_work: None,
            stopped: None,
            path: None,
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
        panic!("physical root report");
    };
    let prefix = o.prefix.as_ref().is_some_and(|(text, methods)| {
        *text == report.text && *methods == serde_json::to_value(&report.methods).unwrap()
    });
    let stop = matches!(mode, "items" | "code" | "cancel" | "elapsed");
    let expected = if !stop {
        matches!(report.execution, ExecutionReport::Complete { .. })
    } else if mode == "cancel" {
        matches!(report.execution, ExecutionReport::Cancelled { .. })
    } else {
        matches!(report.execution,ExecutionReport::Partial{reason:TerminationReason::BudgetExceeded{dimension},..}if dimension==match mode{"items"=>jarde_reader::budget::BudgetDimension::ResultItems,"code"=>jarde_reader::budget::BudgetDimension::CodeBytes,_=>jarde_reader::budget::BudgetDimension::ElapsedMillis})
    };
    let raw = o.raw.as_ref();
    let original_once = raw.is_some_and(|raw| {
        o.consumed
            .iter()
            .filter(|value| {
                if raw["channel"] == "report" {
                    value["channel"] == "report"
                        && value["execution"] == raw["execution"]
                        && value["diagnostics"] == raw["diagnostics"]
                } else {
                    *value == raw
                }
            })
            .count()
            == 1
    });
    let diag_once = raw.is_some_and(|raw| {
        if raw["channel"] == "report" {
            raw["diagnostics"].as_array().unwrap().iter().all(|diag| {
                report
                    .diagnostics
                    .iter()
                    .filter(|x| serde_json::to_value(*x).unwrap() == *diag)
                    .count()
                    == 1
            })
        } else {
            report
                .diagnostics
                .iter()
                .any(|d| serde_json::to_value(d).unwrap()["code"] == raw["code"])
        }
    });
    let expected_code = match mode {
        "scope" => "anonymous_interface_xref_scope_incomplete",
        "more" | "unknown" => "anonymous_interface_xref_incomplete",
        "duplicate" | "missing-descendant" => "anonymous_interface_xref_not_unique",
        _ => "anonymous_interface_child_additional_use",
    };
    let refusal = report
        .diagnostics
        .iter()
        .any(|d| serde_json::to_value(d).unwrap()["code"] == expected_code);
    let no_work = delta(o.stopped, work()) == Some((0, 0, 0, [0; 6]));
    let passed = if mode == "none" {
        o.entries == 1 && o.accepted && expected
    } else if stop {
        o.entries == 1
            && o.requests == 1
            && !o.accepted
            && expected
            && prefix
            && no_work
            && original_once
            && diag_once
    } else {
        o.entries == 1
            && !o.accepted
            && o.mutated
            && prefix
            && refusal
            && (mode != "scope"
                || o.requests == 0 && delta(o.entry_work, work()) == Some((0, 0, 0, [0; 6])))
    };
    let record = serde_json::json!({"case":case,"mode":mode,"path":o.path,"definition":o.definition,"entries":o.entries,"requests":o.requests,"accepted":o.accepted,"mutated":o.mutated,"raw":o.raw,"mutant":o.mutant,"consumed":o.consumed,"execution":report.execution,"diagnostics":report.diagnostics,"usage":report.usage,"prefix_unchanged":prefix,"expected_execution":expected,"original_consumed_once":original_once,"diagnostics_preserved":diag_once,"refusal_code":expected_code,"refusal_recorded":refusal,"actual_since_entry":delta(o.entry_work,work()),"actual_after_stop":delta(o.stopped,work()),"no_later_work":no_work,"passed":passed});
    println!("CH_OWNER_CENSUS {}", record);
    record
}
#[test]
#[cfg(feature = "test-support")]
fn ch_owner_census_same_run_facts_and_path_capabilities_are_closed() {
    let mut failures = Vec::new();
    for case in CASES {
        let r = run(case, "none");
        if !r["passed"].as_bool().unwrap() {
            failures.push((case, "none"));
        }
    }
    for (case, mode) in [
        ("interface", "scope"),
        ("interface", "more"),
        ("interface", "unknown"),
        ("interface", "uncertain"),
        ("interface", "duplicate"),
        ("nested-parent", "missing-descendant"),
        ("super", "handle"),
        ("super", "special"),
        ("super", "unwidened"),
    ] {
        let r = run(case, mode);
        if !r["passed"].as_bool().unwrap() {
            failures.push((case, mode));
        }
    }
    assert!(failures.is_empty(), "owner policy failures: {failures:?}");
}
#[test]
#[cfg(feature = "test-support")]
fn ch_owner_scan_original_stops_reach_every_public_consumer() {
    let mut failures = Vec::new();
    for case in CASES {
        for mode in ["items", "code", "cancel", "elapsed"] {
            let r = run(case, mode);
            if !r["passed"].as_bool().unwrap() {
                failures.push((case, mode));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "owner scan stop relay failures: {failures:?}"
    );
}
