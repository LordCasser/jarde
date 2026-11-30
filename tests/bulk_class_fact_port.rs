//! One class task opens one fact port. `Host.first` and `Host.second` both allocate
//! `Dep` and call its reference overload, so the presentation reads that dependency
//! once: the first caller is charged and the later caller is not. A local output
//! stop on the larger method does not close the operation or erase the later proof.

mod bulk_support;

use bulk_support::{STORE, container_roots, environment, open, request, tree_scope, zip};
use jarde::*;
use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Seen {
    event: MethodResultEvent,
}

impl Seen {
    fn name(&self) -> &[u8] {
        &self.event.method.name.0
    }

    fn host(&self) -> bool {
        self.event
            .method
            .owner
            .location
            .entry()
            .is_some_and(|entry| entry.raw_name.0.ends_with(b"Host.class"))
    }

    fn recovered(&self) -> Option<&RecoveredMethod> {
        match &self.event.delivery {
            MethodDelivery::Recovered(recovered) => Some(recovered),
            _ => None,
        }
    }

    fn text(&self) -> &str {
        self.recovered()
            .map(|recovered| recovered.recovery().text.as_str())
            .unwrap_or("")
    }

    fn headers(&self) -> (u64, u64) {
        let Some(recovered) = self.recovered() else {
            return (0, 0);
        };
        let analysis = usage_of(&recovered.analysis().execution).class_headers;
        let recovery = usage_of(&recovered.recovery().execution).class_headers;
        (analysis, recovery.saturating_sub(analysis))
    }

    fn output_bytes(&self) -> u64 {
        match &self.event.delivery {
            MethodDelivery::Recovered(recovered) => {
                usage_of(&recovered.recovery().execution).output_bytes
            }
            MethodDelivery::NoBody { analysis } => usage_of(&analysis.execution).output_bytes,
            MethodDelivery::Refused { execution, .. }
            | MethodDelivery::Oversized { execution, .. } => usage_of(execution).output_bytes,
        }
    }

    fn output_stop(&self) -> bool {
        planes(&self.event.delivery).iter().any(|plane| {
            matches!(
                stop_reason(plane),
                Some(TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                })
            )
        })
    }

    fn complete(&self) -> bool {
        self.recovered().is_some_and(|recovered| {
            matches!(
                recovered.recovery().execution,
                ExecutionReport::Complete { .. }
            ) && matches!(
                recovered.analysis().execution,
                ExecutionReport::Complete { .. }
            )
        })
    }

    fn diagnostic_codes(&self) -> Vec<&str> {
        match &self.event.delivery {
            MethodDelivery::Recovered(recovered) => recovered
                .recovery()
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.as_str())
                .collect(),
            MethodDelivery::NoBody { analysis } => analysis
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.as_str())
                .collect(),
            MethodDelivery::Refused { diagnostics, .. } => diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.as_str())
                .collect(),
            MethodDelivery::Oversized {
                diagnostic_codes, ..
            } => diagnostic_codes.iter().map(String::as_str).collect(),
        }
    }
}

fn usage_of(report: &ExecutionReport) -> &UsageSnapshot {
    match report {
        ExecutionReport::Complete { usage }
        | ExecutionReport::Partial { usage, .. }
        | ExecutionReport::Cancelled { usage }
        | ExecutionReport::Failed { usage, .. } => usage,
    }
}

fn stop_reason(report: &ExecutionReport) -> Option<&TerminationReason> {
    match report {
        ExecutionReport::Partial { reason, .. } | ExecutionReport::Failed { reason, .. } => {
            Some(reason)
        }
        ExecutionReport::Complete { .. } | ExecutionReport::Cancelled { .. } => None,
    }
}

fn planes(delivery: &MethodDelivery) -> Vec<&ExecutionReport> {
    match delivery {
        MethodDelivery::Recovered(recovered) => vec![
            &recovered.analysis().execution,
            &recovered.recovery().execution,
        ],
        MethodDelivery::NoBody { analysis } => vec![&analysis.execution],
        MethodDelivery::Refused { execution, .. } | MethodDelivery::Oversized { execution, .. } => {
            vec![execution]
        }
    }
}

struct Capture {
    methods: Vec<MethodResultEvent>,
}

impl RecoverySink for Capture {
    fn header(
        &mut self,
        _event: &BulkHeaderEvent,
        _delivery: DeliveryAccount,
    ) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn class_prepared(&mut self, _event: &ClassPreparedEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn method(&mut self, event: &MethodResultEvent) -> Result<SinkControl> {
        self.methods.push(event.clone());
        Ok(SinkControl::Continue)
    }

    fn class_end(&mut self, _event: &ClassEndEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn diagnostic(&mut self, _event: &BulkDiagnosticEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }

    fn final_event(&mut self, _event: &BulkFinalEvent) -> Result<SinkControl> {
        Ok(SinkControl::Continue)
    }
}

fn fixture() -> Vec<u8> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("jarde-bulk-port-{}-{nonce}", std::process::id()));
    let classes = directory.join("share");
    fs::create_dir_all(&classes).expect("the compile directory is created");
    let mut body = String::from("        int n = 0;\n");
    for step in 0..40 {
        body.push_str(&format!(
            "        new Dep().use(\"a{step}\");\n        n = n + {step};\n"
        ));
    }
    body.push_str("        return n;\n");
    fs::write(
        classes.join("Dep.java"),
        "package share;\npublic class Dep {\n    public void use(Object value) {}\n    public void use(String value) {}\n}\n",
    )
    .expect("Dep source is written");
    fs::write(
        classes.join("Host.java"),
        format!(
            "package share;\npublic class Host {{\n    public int first() {{\n{body}    }}\n    public int second() {{\n        new Dep().use(\"b\");\n        return 1;\n    }}\n}}\n"
        ),
    )
    .expect("Host source is written");
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(classes.join("Dep.java"))
        .arg(classes.join("Host.java"))
        .output()
        .expect("javac runs");
    let dependency = fs::read(classes.join("Dep.class")).ok();
    let host = fs::read(classes.join("Host.class")).ok();
    fs::remove_dir_all(&directory).expect("the compile directory is removed");
    assert!(
        compiled.status.success(),
        "javac compiles the pair:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    zip(&[
        (
            b"share/Dep.class",
            dependency.expect("Dep class is read").as_slice(),
            STORE,
        ),
        (
            b"share/Host.class",
            host.expect("Host class is read").as_slice(),
            STORE,
        ),
    ])
}

fn recover(method_output_bytes: Option<u64>) -> (BulkRecoveryReport, Vec<Seen>) {
    let (snapshot, _opened) = open(fixture());
    let content = vec![snapshot.clone()];
    let mut budget = Budget::new(bulk_support::limits());
    let roots = container_roots(&snapshot, &mut budget, &[b""]);
    let mut request = request(environment(&snapshot, tree_scope(), roots), 1);
    if let Some(limit) = method_output_bytes {
        request.method_limits.output_bytes = limit;
    }
    let mut sink = Capture {
        methods: Vec::new(),
    };
    let report = Engine::new()
        .recover_all(&content, &request, &mut budget, &mut sink)
        .expect("the class task returns");
    let methods = sink
        .methods
        .into_iter()
        .map(|event| Seen { event })
        .collect();
    (report, methods)
}

fn host<'a>(methods: &'a [Seen], name: &[u8]) -> &'a Seen {
    methods
        .iter()
        .find(|method| method.host() && method.name() == name)
        .unwrap_or_else(|| {
            let delivered: Vec<&[u8]> = methods.iter().map(Seen::name).collect();
            panic!("Host.{name:?} is delivered among {delivered:?}")
        })
}

#[test]
fn one_class_task_charges_a_shared_dependency_header_once() {
    let (report, methods) = recover(None);
    assert!(report.stop.is_none(), "{:?}", report.stop);
    assert_eq!(report.summary.status(), "complete", "{:?}", report.summary);
    let first = host(&methods, b"first");
    let second = host(&methods, b"second");
    assert!(first.complete(), "first proves: {}", first.text());
    assert!(second.complete(), "second proves: {}", second.text());
    assert!(first.text().contains("use("), "{}", first.text());
    assert!(second.text().contains("use("), "{}", second.text());
    let (first_analysis, first_presentation) = first.headers();
    let (second_analysis, second_presentation) = second.headers();
    assert!(
        first_presentation > second_presentation,
        "the shared Dep header is charged on the first caller only: \
         first analysis {first_analysis} presentation {first_presentation}; \
         second analysis {second_analysis} presentation {second_presentation}"
    );
    assert_eq!(
        second_presentation, 0,
        "the later caller does not materialize Dep again"
    );
    assert!(
        first.output_bytes() > second.output_bytes(),
        "the local-stop case needs a larger first method: {} against {}",
        first.output_bytes(),
        second.output_bytes()
    );

    let (stopped, again) = recover(Some(second.output_bytes()));
    assert!(
        stopped.stop.is_none(),
        "a method-local output stop is not an operation stop: {:?}",
        stopped.stop
    );
    let stopped_first = host(&again, b"first");
    let stopped_second = host(&again, b"second");
    assert!(
        stopped_first.output_stop(),
        "the larger method stops on its own output budget; diagnostics {:?}; text {}",
        stopped_first.diagnostic_codes(),
        stopped_first.text()
    );
    assert!(
        !stopped_first.diagnostic_codes().is_empty() || stopped_first.output_stop(),
        "the stopped method keeps a budget stop or its diagnostic"
    );
    assert!(
        stopped_second.complete() && stopped_second.text().contains("use("),
        "the later method still proves after the local stop: complete {} text {} diagnostics {:?}",
        stopped_second.complete(),
        stopped_second.text(),
        stopped_second.diagnostic_codes()
    );
}
