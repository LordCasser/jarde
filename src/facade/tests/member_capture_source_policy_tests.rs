use super::*;
use jarde_reader::ledger::{OperationLedger, UsageOwner};
use std::cell::RefCell;
type Work = (u64, u64, u64, [u64; 6]);
struct Observation {
    mode: &'static str,
    entry: Option<Work>,
    requests: Vec<PhysicalMethodId>,
    reports: Vec<serde_json::Value>,
    stopped: Option<Work>,
}
thread_local! { static OBSERVED: RefCell<Option<Observation>> = const { RefCell::new(None) }; }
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
pub(super) fn before_ir(id: &PhysicalMethodId, budget: &mut Budget) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        o.requests.push(id.clone());
        if o.requests.len() != 1 || o.mode.is_empty() {
            return;
        }
        let mut limits = budget.limits().clone();
        match o.mode {
            "analysis" => limits.analysis_steps = 0,
            "body" => limits.method_bodies = 0,
            "elapsed" => limits.elapsed_millis = 0,
            "cancel" => budget.cancellation_token().cancel(),
            _ => unreachable!(),
        }
        let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
        budget.with_ledger(OperationLedger::new(&entry), UsageOwner::Methods);
    });
}
pub(super) fn after_ir(value: &jarde_jvm::method_ir::MethodIrAnalysis) {
    OBSERVED.with(|x|{let mut x=x.borrow_mut();let Some(o)=x.as_mut() else {return;};
        o.reports.push(serde_json::json!({"method":value.report().method,"execution":value.report().execution,"diagnostics":value.report().diagnostics}));
        if ends_the_request(&value.report().execution) && o.stopped.is_none(){o.stopped=work();}
    });
}
fn failure(value: &DependencyProofFailure) -> serde_json::Value {
    match value {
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
const OUTER: &[u8] =
    include_bytes!("../../../tests/fixtures/s1-raw-anonymous/outer-supp/input.jar");
const NESTED: &[u8] =
    include_bytes!("../../../tests/fixtures/s1-raw-anonymous/nested-root/input.jar");
fn run(
    mode: &'static str,
    jar: &[u8],
    child_name: &str,
    outer: &str,
    mutant: Option<&str>,
) -> serde_json::Value {
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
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
        loader: LoaderId("app".into()),
    }
    .build(slice::from_ref(&snapshot))
    .unwrap();
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let (definition, read) = resolve_class_source_dependency_read_raw(
        slice::from_ref(&snapshot),
        &environment,
        None,
        &JvmBytes::from_unicode(child_name).0,
        ClassSourceContext::DIRECT,
        &mut execution,
        &mut budget,
    )
    .unwrap()
    .unwrap();
    let mut facts = read.facts.clone();
    match mutant {
        Some("field-count") => facts.field_count += 1,
        Some("method-count") => facts.method_count += 1,
        Some("field-extra") => {
            facts.fields.push(facts.fields[0].clone());
            facts.field_count += 1;
        }
        Some("code-missing") => facts.methods[0]
            .attributes
            .retain(|a| a.name.raw().0 != b"Code"),
        None => {}
        _ => unreachable!(),
    }
    OBSERVED.with(|x| {
        *x.borrow_mut() = Some(Observation {
            mode,
            entry: work(),
            requests: Vec::new(),
            reports: Vec::new(),
            stopped: None,
        })
    });
    let result = prove_anonymous_capture(
        slice::from_ref(&snapshot),
        &environment,
        AnonymousCaptureTarget {
            child_definition: &definition,
            outer_name: &JvmBytes::from_unicode(outer).0,
            child: &facts,
            receiver:
                jarde_java::class_unit::channels::nested_family::CaptureReadReceiver::EntryThis,
        },
        &mut execution,
        &mut budget,
    );
    let after = work();
    let o = OBSERVED.with(|x| x.borrow_mut().take()).unwrap();
    let output = match &result {
        Ok(proof) => serde_json::json!({"channel":"ok","proof":proof}),
        Err(e) => failure(e),
    };
    if mode.is_empty() && mutant.is_none() {
        let proof = result
            .as_ref()
            .unwrap()
            .as_ref()
            .expect("physical capture proved");
        assert_eq!(proof.constructor.owner, definition);
        assert_eq!(proof.field_name, facts.fields[0].name.raw().clone());
    }
    if mutant.is_some() {
        assert!(matches!(result, Ok(None)));
        assert!(o.requests.is_empty());
        if let Some(d) = delta(o.entry, after) {
            assert_eq!(d, (0, 0, 0, [0; 6]));
        }
    }
    if !mode.is_empty() {
        assert_eq!(o.requests.len(), 1);
        let raw = o.reports.first().expect("actual IR report");
        assert!(matches!(result, Err(DependencyProofFailure::Report { .. })));
        assert!(!matches!(execution, ExecutionReport::Complete { .. }));
        assert_eq!(output["channel"], "report");
        assert_eq!(output["execution"], raw["execution"]);
        assert_eq!(output["diagnostics"], raw["diagnostics"]);
        if let Some(d) = delta(o.stopped, after) {
            assert_eq!(d, (0, 0, 0, [0; 6]));
        }
    }
    let record = serde_json::json!({"mode":mode,"child":child_name,"mutant":mutant,"requests":o.requests,"raw_reports":o.reports,"result":output,"execution":execution,"usage":budget.usage(),"work":delta(o.entry,after),"work_after_stop":delta(o.stopped,after)});
    println!("CD_CAPTURE_CONTROL {}", record);
    record
}
#[test]
fn cd_capture_success_keeps_exact_physical_field_constructor_and_reads() {
    let outer = run("", OUTER, "p/𐐀Inner$1", "p/𐐀Inner", None);
    assert!(
        !outer["result"]["proof"]["reads"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let nested = run("", NESTED, "p/𐐀Nested$1$1", "p/𐐀Nested$1", None);
    assert!(
        nested["result"]["proof"]["reads"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn cd_capture_closed_table_refusals_start_no_actual_reader_body_or_ir_work() {
    for mutant in ["field-count", "method-count", "field-extra", "code-missing"] {
        run("", OUTER, "p/𐐀Inner$1", "p/𐐀Inner", Some(mutant));
    }
}
#[test]
fn cd_capture_actual_ir_stop_preserves_original_typed_report() {
    for mode in ["analysis", "body", "cancel", "elapsed"] {
        run(mode, OUTER, "p/𐐀Inner$1", "p/𐐀Inner", None);
    }
}
