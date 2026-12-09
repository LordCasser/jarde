use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::{
    fs,
    io::{Cursor, Write},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn class_source(bytes: &[u8], name: &str) -> ClassSourceReport {
    let engine = Engine::new();
    let snapshot = engine
        .open(
            ArtifactInput::bytes(bytes.to_vec()),
            &mut task_budget(&[]).unwrap(),
        )
        .unwrap();
    let request = request(&snapshot, name);
    match engine
        .class_source(&[snapshot], &request, &mut task_budget(&[]).unwrap())
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source result: {other:?}"),
    }
}

fn request(snapshot: &ArtifactSnapshot, name: &str) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
    }
}

fn compiled_bytes(name: &str, java: &str) -> Vec<u8> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-ordinary-generic-{name}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join(format!("{name}.java"));
    fs::write(&path, java).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg("-d")
        .arg(&dir)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let bytes = fs::read(dir.join(format!("{name}.class"))).unwrap();
    fs::remove_dir_all(dir).unwrap();
    bytes
}

fn compile_source(name: &str, java: &str) -> ClassSourceReport {
    class_source(&compiled_bytes(name, java), name)
}

fn recompile(name: &str, java: &str) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-ordinary-generic-recompile-{name}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join(format!("{name}.java"));
    fs::write(&path, java).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg("-d")
        .arg(&dir)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}\n{java}",
        String::from_utf8_lossy(&compile.stderr)
    );
    fs::remove_dir_all(dir).unwrap();
}

fn java_output(name: &str, java: &str, runner: &str) -> String {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-ordinary-run-{name}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let class = dir.join(format!("{name}.java"));
    let runner_path = dir.join("OrdinaryReflectionRunner.java");
    fs::write(&class, java).unwrap();
    fs::write(&runner_path, runner).unwrap();
    let compile = Command::new("javac")
        .args(["--release", "8", "-Xlint:-options"])
        .arg("-d")
        .arg(&dir)
        .arg(&class)
        .arg(&runner_path)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}\n{java}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(&dir)
        .arg("OrdinaryReflectionRunner")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    fs::remove_dir_all(dir).unwrap();
    String::from_utf8(run.stdout).unwrap()
}

#[test]
fn frozen_identity_shapes_and_raw_control_project_together() {
    let report = compile_source(
        "OrdinaryParameterizedSignatures",
        include_str!(
            "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/ordinary-parameterized-signatures/OrdinaryParameterizedSignatures.java"
        ),
    );
    for declaration in [
        "java.lang.Iterable<java.lang.String> strings(java.lang.Iterable<java.lang.String> arg0)",
        "java.util.List<? extends java.lang.Number> numbers(java.util.List<? extends java.lang.Number> arg0)",
        "java.util.Map<java.lang.String, java.util.List<java.lang.Integer>> nested(java.util.Map<java.lang.String, java.util.List<java.lang.Integer>> arg0)",
        "java.util.List<java.lang.String>[] arrays(java.util.List<java.lang.String>[] arg0)",
        "java.util.List raw(java.util.List arg0)",
    ] {
        assert!(
            report.text.contains(declaration),
            "{declaration}: {}",
            report.text
        );
    }
    assert!(
        !report.text.contains("generic Signature projection refused"),
        "{}",
        report.text
    );
    recompile("OrdinaryParameterizedSignatures", &report.text);
}

#[test]
fn evidence_selection_preserves_source_and_independent_method_reports() {
    let name = "OrdinaryParameterizedSignatures";
    let bytes = compiled_bytes(
        name,
        include_str!(
            "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/ordinary-parameterized-signatures/OrdinaryParameterizedSignatures.java"
        ),
    );
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes), &mut task_budget(&[]).unwrap())
        .unwrap();
    let request = request(&snapshot, name);
    let run = |evidence: RecoveryEvidenceRequest| match engine
        .class_source_with_evidence(
            std::slice::from_ref(&snapshot),
            &request,
            &evidence,
            &mut task_budget(&[]).unwrap(),
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source result: {other:?}"),
    };
    let essential = run(RecoveryEvidenceRequest::essential());
    let all = run(RecoveryEvidenceRequest::all());
    assert_eq!(essential.text, all.text);
    assert_eq!(essential.methods.len(), all.methods.len());
    for (left, right) in essential.methods.iter().zip(&all.methods) {
        assert_eq!(left.item.identity, right.item.identity);
        if let (
            ClassSourceOutcome::Recovered { report: left, .. },
            ClassSourceOutcome::Recovered { report: right, .. },
        ) = (&left.outcome, &right.outcome)
        {
            assert_eq!(left.text, right.text);
        }
    }
}

#[test]
fn budget_and_cancellation_never_publish_a_partial_parameterized_header() {
    let name = "OrdinaryAtomic";
    let bytes = compiled_bytes(
        name,
        r#"
        import java.util.List;
        public class OrdinaryAtomic {
            public static List<String> pass(List<String> input) { return input; }
        }
    "#,
    );
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes), &mut task_budget(&[]).unwrap())
        .unwrap();
    let request = request(&snapshot, name);
    let baseline = match engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &request,
            &mut task_budget(&[]).unwrap(),
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected baseline: {other:?}"),
    };
    let full = "java.util.List<java.lang.String> pass(java.util.List<java.lang.String> arg0)";
    let erased = "java.util.List pass(java.util.List arg0)";
    assert!(baseline.text.contains(full));
    for (dimension, used) in [
        (
            BudgetDimension::AttributeBytes,
            baseline.usage.attribute_bytes,
        ),
        (
            BudgetDimension::AnalysisSteps,
            baseline.usage.analysis_steps,
        ),
        (BudgetDimension::OutputBytes, baseline.usage.output_bytes),
    ] {
        let mut limits = task_limits(&[]).unwrap();
        let limit = used.saturating_sub(1);
        match dimension {
            BudgetDimension::AttributeBytes => limits.attribute_bytes = limit,
            BudgetDimension::AnalysisSteps => limits.analysis_steps = limit,
            BudgetDimension::OutputBytes => limits.output_bytes = limit,
            _ => unreachable!(),
        }
        let outcome = engine
            .class_source(
                std::slice::from_ref(&snapshot),
                &request,
                &mut Budget::new(limits),
            )
            .unwrap();
        if let OperationOutcome::Performed(report) = outcome
            && let Some(method) = report
                .methods
                .iter()
                .find(|method| method.item.name.raw().0 == b"pass")
        {
            assert_eq!(
                method.item.descriptor.raw().0,
                b"(Ljava/util/List;)Ljava/util/List;"
            );
            assert!(
                method
                    .declaration
                    .as_deref()
                    .is_some_and(|text| text.contains(full) || text.contains(erased)),
                "{dimension:?}: {}",
                report.text
            );
        }
    }
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let outcome = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &request,
            &mut Budget::with_cancellation_token(task_limits(&[]).unwrap(), cancellation),
        )
        .unwrap();
    if let OperationOutcome::Performed(report) = outcome {
        assert!(!report.text.contains(full));
    }
}

#[test]
fn ordinary_wildcards_instance_and_bodyless_members_are_complete() {
    let original = r#"
        import java.util.List;
        public abstract class OrdinaryKinds {
            public List<? super Number> instance(List<? super Number> input) { return input; }
            public abstract List<?> absent(List<?> input);
            public native List<String>[] nativeCall(List<String>[] input);
        }
    "#;
    let report = compile_source("OrdinaryKinds", original);
    assert!(report.text.contains("java.util.List<? super java.lang.Number> instance(java.util.List<? super java.lang.Number> arg1)"), "{}", report.text);
    assert!(
        report
            .text
            .contains("abstract java.util.List<?> absent(java.util.List<?> arg1);"),
        "{}",
        report.text
    );
    assert!(report.text.contains("native java.util.List<java.lang.String>[] nativeCall(java.util.List<java.lang.String>[] arg1);"), "{}", report.text);
    recompile("OrdinaryKinds", &report.text);
    let runner = r#"
        import java.lang.reflect.Method;
        import java.util.List;
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) throws Exception {
                for (String name : new String[] {"instance", "absent", "nativeCall"}) {
                    Method method = OrdinaryKinds.class.getMethod(name, name.equals("nativeCall") ? List[].class : List.class);
                    System.out.println(name + ":" + method.getGenericParameterTypes()[0].getTypeName()
                        + ":" + method.getGenericReturnType().getTypeName());
                }
            }
        }
    "#;
    assert_eq!(
        java_output("OrdinaryKinds", original, runner),
        java_output("OrdinaryKinds", &report.text, runner)
    );
}

#[test]
fn interface_bodyless_method_keeps_its_generic_return() {
    let original = r#"
        import java.util.List;
        public interface OrdinaryInterface {
            List<? extends Number> get(List<? extends Number> input);
        }
    "#;
    let report = compile_source("OrdinaryInterface", original);
    assert!(report.text.contains("java.util.List<? extends java.lang.Number> get(java.util.List<? extends java.lang.Number> arg1);"), "{}", report.text);
    recompile("OrdinaryInterface", &report.text);
    let runner = r#"
        import java.util.List;
        import java.lang.reflect.Method;
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) throws Exception {
                Method method = OrdinaryInterface.class.getMethod("get", List.class);
                System.out.print(method.getGenericParameterTypes()[0].getTypeName()
                    + "|" + method.getGenericReturnType().getTypeName());
            }
        }
    "#;
    assert_eq!(
        java_output("OrdinaryInterface", original, runner),
        java_output("OrdinaryInterface", &report.text, runner)
    );
}

#[test]
fn varargs_exception_and_method_annotation_keep_their_positions() {
    let report = compile_source(
        "OrdinaryDecorations",
        r#"
        import java.util.List;
        import java.io.IOException;
        public class OrdinaryDecorations {
            @Deprecated
            @SafeVarargs
            public static List<String>[] spread(@Deprecated List<String>... values) throws IOException {
                return values;
            }
        }
    "#,
    );
    assert!(
        report.text.contains("@java.lang.Deprecated"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("@java.lang.SafeVarargs"),
        "{}",
        report.text
    );
    assert!(report.text.contains("java.util.List<java.lang.String>[] spread(@java.lang.Deprecated java.util.List<java.lang.String>... arg0) throws java.io.IOException"), "{}", report.text);
    recompile("OrdinaryDecorations", &report.text);
}

#[test]
fn class_variable_and_unproved_body_keep_their_separate_evidence() {
    let class_variable = compile_source(
        "OrdinaryClassVariable",
        r#"
        import java.util.List;
        public class OrdinaryClassVariable<T> {
            public List<T> pass(List<T> input) { return input; }
        }
    "#,
    );
    assert!(
        class_variable
            .text
            .contains("class OrdinaryClassVariable<T>"),
        "{}",
        class_variable.text
    );
    assert!(
        class_variable
            .text
            .contains("java.util.List<T> pass(java.util.List<T> arg1)"),
        "{}",
        class_variable.text
    );
    recompile("OrdinaryClassVariable", &class_variable.text);

    let cast = compile_source(
        "OrdinaryCast",
        r#"
        import java.util.List;
        public class OrdinaryCast {
            @SuppressWarnings("unchecked")
            public static List<String> convert(List<Integer> input) { return (List<String>) (List<?>) input; }
        }
    "#,
    );
    assert!(
        cast.text.contains("ordinary_generic_source_unproved"),
        "{}",
        cast.text
    );
    assert!(
        !cast
            .text
            .contains("java.util.List<java.lang.String> convert")
    );
}

#[test]
fn class_variable_direct_return_preserves_generic_caller_and_reflection() {
    let original = r#"
        public class ClassVariableIdentity<U> {
            public U identity(U input) { return input; }
        }
    "#;
    let report = compile_source("ClassVariableIdentity", original);
    assert!(
        report.text.contains("class ClassVariableIdentity<U>"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("U identity(U arg1)"),
        "{}",
        report.text
    );
    let runner = r#"
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) throws Exception {
                ClassVariableIdentity<String> value = new ClassVariableIdentity<String>();
                System.out.println(value.identity("hello"));
                System.out.println(ClassVariableIdentity.class.getTypeParameters()[0].getName());
                System.out.println(ClassVariableIdentity.class.getMethod("identity", Object.class).getGenericReturnType().getTypeName());
            }
        }
    "#;
    assert_eq!(
        java_output("ClassVariableIdentity", original, runner),
        java_output("ClassVariableIdentity", &report.text, runner)
    );
}

#[test]
fn class_variable_header_is_atomic_across_evidence_and_budget() {
    let name = "ClassVariableAtomic";
    let bytes = compiled_bytes(
        name,
        "public class ClassVariableAtomic<U> { public U identity(U input) { return input; } }",
    );
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes), &mut task_budget(&[]).unwrap())
        .unwrap();
    let request = request(&snapshot, name);
    let run = |evidence: RecoveryEvidenceRequest, budget: &mut Budget| match engine
        .class_source_with_evidence(std::slice::from_ref(&snapshot), &request, &evidence, budget)
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source result: {other:?}"),
    };
    let baseline = run(
        RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let all = run(
        RecoveryEvidenceRequest::all(),
        &mut task_budget(&[]).unwrap(),
    );
    assert_eq!(baseline.text, all.text);
    assert!(baseline.text.contains("class ClassVariableAtomic<U>"));
    for (dimension, used) in [
        (
            BudgetDimension::AttributeBytes,
            baseline.usage.attribute_bytes,
        ),
        (
            BudgetDimension::AnalysisSteps,
            baseline.usage.analysis_steps,
        ),
        (BudgetDimension::OutputBytes, baseline.usage.output_bytes),
    ] {
        let mut limits = task_limits(&[]).unwrap();
        let limit = used.saturating_sub(1);
        match dimension {
            BudgetDimension::AttributeBytes => limits.attribute_bytes = limit,
            BudgetDimension::AnalysisSteps => limits.analysis_steps = limit,
            BudgetDimension::OutputBytes => limits.output_bytes = limit,
            _ => unreachable!(),
        }
        if let OperationOutcome::Performed(report) = engine
            .class_source(
                std::slice::from_ref(&snapshot),
                &request,
                &mut Budget::new(limits),
            )
            .unwrap()
        {
            let class_has_variable = report.declaration.as_ref().is_some_and(|declaration| {
                declaration.declaration.contains("ClassVariableAtomic<U>")
            });
            if !class_has_variable {
                assert!(!report.text.contains("U identity(U"), "{}", report.text);
            }
        }
    }
}

#[test]
fn bounded_class_variable_on_bodyless_interface_preserves_reflection() {
    let name = "ClassVariableNoBody";
    let original = r#"
        public interface ClassVariableNoBody<U extends Number & java.io.Serializable> {
            U identity(U input);
        }
    "#;
    let bytes = compiled_bytes(name, original);
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes), &mut task_budget(&[]).unwrap())
        .unwrap();
    let request = request(&snapshot, name);
    let run = |evidence: Option<&RecoveryEvidenceRequest>| {
        let outcome = match evidence {
            Some(evidence) => engine.class_source_with_evidence(
                std::slice::from_ref(&snapshot),
                &request,
                evidence,
                &mut task_budget(&[]).unwrap(),
            ),
            None => engine.class_source(
                std::slice::from_ref(&snapshot),
                &request,
                &mut task_budget(&[]).unwrap(),
            ),
        }
        .unwrap();
        match outcome {
            OperationOutcome::Performed(report) => report,
            other => panic!("unexpected class-source result: {other:?}"),
        }
    };
    let report = run(Some(&RecoveryEvidenceRequest::essential()));
    let mapped = run(None);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert!(matches!(mapped.execution, ExecutionReport::Complete { .. }));
    assert_eq!(report.text, mapped.text);
    assert_eq!(report.usage.method_bodies, 0);
    assert_eq!(mapped.usage.method_bodies, 0);
    assert_eq!(report.class_map.state(), &ClassSourceMapState::NotRequested);
    assert!(report.class_map.metadata().is_empty());
    assert_eq!(
        report.usage.ir_items, 0,
        "essential evidence has no source-map IR"
    );

    let identity = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"identity")
        .expect("the physical interface method remains visible");
    assert!(matches!(identity.outcome, ClassSourceOutcome::NoBody));
    assert!(
        identity
            .markers
            .iter()
            .any(|marker| marker.contains("physical NoBody/Signature erasure proof"))
    );
    assert!(
        report.text.contains(
            "interface ClassVariableNoBody<U extends java.lang.Number & java.io.Serializable>"
        ),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("U identity(U arg1);"),
        "{}",
        report.text
    );

    assert_eq!(mapped.class_map.state(), &ClassSourceMapState::Complete);
    assert_eq!(
        mapped.usage.ir_items - report.usage.ir_items,
        mapped.class_map.metadata().len() as u64,
        "the IR-item delta equals the emitted metadata origins"
    );
    assert_eq!(mapped.class_map.metadata().len(), 2);
    let header = mapped
        .class_map
        .metadata()
        .iter()
        .find(|metadata| metadata.kind == ClassSourceMetadataKind::ClassHeader)
        .expect("ClassHeader metadata origin");
    assert!(mapped.text[header.start..header.end].contains("ClassVariableNoBody<U"));
    assert!(matches!(
        header.anchor,
        MemberFamilyPhysicalAnchor::ClassDefinition { ref definition }
            if definition == &mapped.class
    ));
    let method = mapped
        .class_map
        .metadata()
        .iter()
        .find(|metadata| metadata.kind == ClassSourceMetadataKind::MethodDeclaration)
        .expect("MethodDeclaration metadata origin");
    assert!(mapped.text[method.start..method.end].contains("U identity(U arg1);"));
    assert!(matches!(
        method.anchor,
        MemberFamilyPhysicalAnchor::MethodSignature { ref method, .. }
            if method == &identity.item.identity
    ));
    assert!(mapped.class_map.metadata().iter().all(|metadata| matches!(
        metadata.kind,
        ClassSourceMetadataKind::ClassHeader | ClassSourceMetadataKind::MethodDeclaration
    )));
    assert!(
        mapped
            .class_map
            .records()
            .iter()
            .all(|record| { record.kind != MemberFamilyDerivedKind::MethodBodyOrigin })
    );

    let runner = r#"
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) throws Exception {
                System.out.println(ClassVariableNoBody.class.getTypeParameters()[0].getBounds()[0].getTypeName());
                System.out.println(ClassVariableNoBody.class.getMethod("identity", Number.class).getGenericReturnType().getTypeName());
            }
        }
    "#;
    assert_eq!(
        java_output(name, original, runner),
        java_output(name, &report.text, runner)
    );
}

#[test]
fn parameterized_parent_does_not_publish_an_unproved_class_variable_header() {
    let report = compile_source(
        "ClassVariableParent",
        r#"
        public interface ClassVariableParent<U> extends Comparable<U> {
            U identity(U input);
        }
    "#,
    );
    assert!(
        report
            .text
            .contains("parameterized or nested parent needs a separate inherited-member proof"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("interface ClassVariableParent<U>"));
    assert!(!report.text.contains("U identity(U"));
}

#[test]
fn type_use_annotation_is_a_whole_declaration_refusal() {
    let report = compile_source(
        "OrdinaryTypeUse",
        r#"
        import java.util.List;
        import java.lang.annotation.*;
        @Target(ElementType.TYPE_USE) @Retention(RetentionPolicy.RUNTIME) @interface Mark {}
        public class OrdinaryTypeUse {
            public static List<@Mark String> pass(List<@Mark String> input) { return input; }
        }
    "#,
    );
    assert!(
        report.text.contains("ordinary_generic_source_unproved"),
        "{}",
        report.text
    );
    assert!(
        !report
            .text
            .contains("java.util.List<java.lang.String> pass")
    );
}

#[test]
fn parameter_reassignment_cannot_use_the_identity_body_proof() {
    let report = compile_source(
        "OrdinaryParameterWrite",
        r#"
        import java.util.*;
        public class OrdinaryParameterWrite {
            public static List<String> pass(List<String> input) {
                input = new ArrayList<String>(input);
                return input;
            }
        }
    "#,
    );
    assert!(
        report.text.contains("ordinary_generic_source_unproved"),
        "{}",
        report.text
    );
    assert!(
        !report
            .text
            .contains("java.util.List<java.lang.String> pass")
    );
}

#[test]
fn same_class_overload_caller_proves_the_target_projection() {
    let report = compile_source(
        "Boundaries",
        include_str!(
            "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/ordinary-parameterized-signatures/Boundaries.java"
        ),
    );
    let target = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"bodyOverload")
        .unwrap();
    assert_eq!(
        target.item.descriptor.raw().0,
        b"(Ljava/util/List;)Ljava/util/List;"
    );
    // `overloadedCall`'s `bodyOverload(values)` is the one same-class site: no sibling of that
    // name is declared, the class closes over `Object`, and the site's pool descriptor names this
    // exact member, so `recover-same-class-generic-bindings` proves the binding instead of
    // refusing on the entry's existence.
    assert!(
        target
            .text
            .contains("generic Signature `(Ljava/util/List<Ljava/lang/String;>;)Ljava/util/List<Ljava/lang/String;>;` projected")
            && target.text.contains("same-class call binding proved"),
        "{}",
        target.text
    );
    assert!(target.declaration.as_deref().is_some_and(|declaration| {
        declaration.contains(
            "java.util.List<java.lang.String> bodyOverload(java.util.List<java.lang.String> arg0)",
        )
    }));
    let positive = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"bodyPositive")
        .unwrap();
    assert!(positive.declaration.as_deref().is_some_and(|declaration| declaration.contains("java.util.List<java.lang.String> bodyPositive(java.util.List<java.lang.String> arg0)")));
}

const FROZEN_PLATFORM: &[(&[u8], &[u8])] = &[
    (
        b"java/io/Serializable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/io/Serializable.class"
        ),
    ),
    (
        b"java/lang/CharSequence.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/CharSequence.class"
        ),
    ),
    (
        b"java/lang/Cloneable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Cloneable.class"
        ),
    ),
    (
        b"java/lang/Comparable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Comparable.class"
        ),
    ),
    (
        b"java/lang/Iterable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Iterable.class"
        ),
    ),
    (
        b"java/lang/Object.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Object.class"
        ),
    ),
    (
        b"java/lang/String.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/String.class"
        ),
    ),
    (
        b"java/util/AbstractCollection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractCollection.class"
        ),
    ),
    (
        b"java/util/AbstractList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractList.class"
        ),
    ),
    (
        b"java/util/Collection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/Collection.class"
        ),
    ),
    (
        b"java/util/List.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/List.class"
        ),
    ),
];

fn archive(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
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

fn archive_with_platform(classes: &[(&str, &[u8])]) -> Vec<u8> {
    let paths: Vec<String> = classes
        .iter()
        .map(|(name, _)| format!("{name}.class"))
        .collect();
    let mut entries = FROZEN_PLATFORM.to_vec();
    for (path, (_, bytes)) in paths.iter().zip(classes) {
        entries.push((path.as_bytes(), *bytes));
    }
    archive(&entries)
}

fn class_source_with_platform(classes: &[(&str, &[u8])], name: &str) -> ClassSourceReport {
    platform_class_source(classes, name, None)
}

fn platform_class_source(
    classes: &[(&str, &[u8])],
    name: &str,
    evidence: Option<&RecoveryEvidenceRequest>,
) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(
            ArtifactInput::bytes(archive_with_platform(classes)),
            &mut budget,
        )
        .unwrap();
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
    let outcome = match evidence {
        Some(evidence) => engine.class_source_with_evidence(
            std::slice::from_ref(&snapshot),
            &request,
            evidence,
            &mut budget,
        ),
        None => engine.class_source(std::slice::from_ref(&snapshot), &request, &mut budget),
    }
    .unwrap();
    match outcome {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source result: {other:?}"),
    }
}

fn scratch_dir(label: &str) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "jarde-ordinary-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

fn compile_classes(sources: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
    let dir = scratch_dir("classes");
    let paths: Vec<_> = sources
        .iter()
        .map(|(name, java)| {
            let path = dir.join(format!("{name}.java"));
            fs::write(&path, java).unwrap();
            path
        })
        .collect();
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg("-d")
        .arg(&dir)
        .args(&paths)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let classes = sources
        .iter()
        .map(|(name, _)| {
            (
                (*name).to_owned(),
                fs::read(dir.join(format!("{name}.class"))).unwrap(),
            )
        })
        .collect();
    fs::remove_dir_all(dir).unwrap();
    classes
}

enum CallerPlacement<'a> {
    Class(&'a [u8]),
    Source(&'a str),
}

fn run_caller(
    name: &str,
    caller: CallerPlacement<'_>,
    helpers: &[(&str, &[u8])],
    runner: &str,
) -> String {
    let dir = scratch_dir(name);
    for (helper, bytes) in helpers {
        fs::write(dir.join(format!("{helper}.class")), bytes).unwrap();
    }
    let runner_path = dir.join("OrdinaryReflectionRunner.java");
    fs::write(&runner_path, runner).unwrap();
    let mut sources = vec![runner_path];
    match caller {
        CallerPlacement::Class(bytes) => {
            fs::write(dir.join(format!("{name}.class")), bytes).unwrap();
        }
        CallerPlacement::Source(java) => {
            let path = dir.join(format!("{name}.java"));
            fs::write(&path, java).unwrap();
            sources.push(path);
        }
    }
    let compile = Command::new("javac")
        .args(["--release", "8", "-Xlint:-options"])
        .arg("-cp")
        .arg(&dir)
        .arg("-d")
        .arg(&dir)
        .args(&sources)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(&dir)
        .arg("OrdinaryReflectionRunner")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    fs::remove_dir_all(dir).unwrap();
    String::from_utf8(run.stdout).unwrap()
}

#[test]
fn same_class_static_owner_is_reserved_only_for_proved_generic_calls() {
    let original = r#"
        import java.util.List;
        public class arg0 {
            public static List<String> pick(List<String> value) { return value; }
            public static List<String> probe(List<String> value) { return pick(value); }
            public static int ownCall(int value) { return value + 3; }
            public static int plain(int value) { return ownCall(value); }
        }
    "#;
    let bytes = compiled_bytes("arg0", original);
    let report = class_source_with_platform(&[("arg0", bytes.as_slice())], "arg0");
    assert!(
        report.text.contains("public static int plain(int arg0) {"),
        "same-class ordinary declaration must retain arg0: {}",
        report.text
    );
    assert!(
        report.text.contains("return ownCall(arg0);"),
        "same-class ordinary call must stay a bare name: {}",
        report.text
    );
    assert!(
        report.text.contains("public static java.util.List<java.lang.String> probe(java.util.List<java.lang.String> arg0_2) {"),
        "proved generic call must reserve the owner spelling: {}",
        report.text
    );
    assert!(
        report.text.contains("return arg0.pick(arg0_2);"),
        "proved generic static call keeps its explicit source owner: {}",
        report.text
    );
    recompile("arg0", &report.text);
    let runner = r#"
        import java.util.Collections;
        import java.util.List;
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) {
                List<String> list = Collections.singletonList("retained");
                System.out.println(arg0.plain(7));
                System.out.println(arg0.probe(list) == list);
                System.out.println(arg0.probe(null) == null);
            }
        }
    "#;
    let expected = "10\ntrue\ntrue\n";
    assert_eq!(java_output("arg0", original, runner), expected);
    assert_eq!(java_output("arg0", &report.text, runner), expected);
}

#[test]
fn inherited_external_generic_static_owner_is_reserved_without_rewriting_pool_owner() {
    let parent = r#"
        import java.util.List;
        public class arg0 {
            public static List<String> pick(List<String> value) { return value; }
            public static int plain(int value) { return value + 3; }
        }
    "#;
    let alias = "public class Alias extends arg0 {}";
    let caller = r#"
        import java.util.List;
        public class Caller {
            public static List<String> probe(List<String> value) { return Alias.pick(value); }
            public static int plain(int value) { return Alias.plain(value); }
        }
    "#;
    let compiled = compile_classes(&[("arg0", parent), ("Alias", alias), ("Caller", caller)]);
    let classes: Vec<(&str, &[u8])> = compiled
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    let caller_bytes = classes
        .iter()
        .find(|(name, _)| *name == "Caller")
        .map(|(_, bytes)| *bytes)
        .unwrap();
    let (invoke_bci, pool_index) = inherited_static_invoke(caller_bytes);
    let essential = platform_class_source(
        &classes,
        "Caller",
        Some(&RecoveryEvidenceRequest::essential()),
    );
    let all = platform_class_source(&classes, "Caller", Some(&RecoveryEvidenceRequest::all()));
    assert_eq!(essential.text, all.text);
    let report = &all;

    let probe = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"probe")
        .unwrap();
    let ClassSourceOutcome::Recovered { report: raw, .. } = &probe.outcome else {
        panic!("probe was not recovered: {:?}", probe.outcome);
    };
    assert_eq!(
        raw.evidence.state(RecoveryEvidenceKind::SourceMap),
        EvidenceState::Complete
    );
    let invoke_segments = raw.source_map.of_bci(invoke_bci);
    let owner_anchor = invoke_segments.iter().find(|segment| {
        let primary = segment.origin().primary();
        primary.bci() == invoke_bci
            && primary.cp() == Some(pool_index)
            && primary.method() == Some(&probe.item.identity)
            && segment.text(&raw.text).contains("Alias")
    });
    assert!(
        owner_anchor.is_some(),
        "All source map must tie probe BCI {invoke_bci} CP #{pool_index} to Alias: {:?}",
        raw.source_map
            .of_bci(invoke_bci)
            .iter()
            .map(|segment| {
                let primary = segment.origin().primary();
                (
                    segment.text(&raw.text),
                    primary.bci(),
                    primary.cp(),
                    primary.method().map(|method| method.name.0.clone()),
                )
            })
            .collect::<Vec<_>>()
    );
    assert!(
        raw.text.contains("return Alias.pick(arg0_2);"),
        "ordinary artifact must keep the pool owner and the reserved alias: {}",
        raw.text
    );
    assert!(
        !raw.text.contains("arg0.pick"),
        "ordinary artifact must not adopt the declared owner: {}",
        raw.text
    );
    assert!(
        report.text.contains(
            "public static java.util.List<java.lang.String> probe(java.util.List<java.lang.String> arg0_2)"
        ),
        "declared projection must reserve the declaring type: {}",
        report.text
    );
    assert!(
        report.text.contains("return arg0.pick(arg0_2);"),
        "declared projection must spell the declaring type, not the parameter: {}",
        report.text
    );
    assert!(
        !report.text.contains("return arg0.pick(arg0);"),
        "the parameter must not capture the declaring type: {}",
        report.text
    );

    let plain = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"plain")
        .unwrap();
    let ClassSourceOutcome::Recovered {
        report: raw_plain, ..
    } = &plain.outcome
    else {
        panic!("plain was not recovered: {:?}", plain.outcome);
    };
    assert!(
        raw_plain.text.contains("return Alias.plain(arg0);"),
        "a non-generic inherited call keeps the pool owner and arg0: {}",
        raw_plain.text
    );
    assert!(
        report.text.contains("public static int plain(int arg0)"),
        "no generic proof must not reserve the declaring type: {}",
        report.text
    );
    assert!(
        report.text.contains("return Alias.plain(arg0);"),
        "no generic proof must keep the external pool path: {}",
        report.text
    );
    assert!(
        !report.text.contains("arg0.plain"),
        "no generic proof must not spell the declaring type: {}",
        report.text
    );

    let runner = r#"
        import java.util.ArrayList;
        import java.util.List;
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) {
                List<String> input = new ArrayList<String>();
                input.add("retained");
                System.out.println(Caller.probe(input) == input);
                System.out.println(Caller.probe(input).get(0));
                System.out.println(Caller.probe(null) == null);
                System.out.println(Caller.plain(7));
            }
        }
    "#;
    let helpers: Vec<(&str, &[u8])> = classes
        .iter()
        .copied()
        .filter(|(name, _)| *name != "Caller")
        .collect();
    let expected = run_caller(
        "Caller",
        CallerPlacement::Class(caller_bytes),
        &helpers,
        runner,
    );
    assert_eq!(expected, "true\nretained\ntrue\n10\n");
    assert_eq!(
        run_caller(
            "Caller",
            CallerPlacement::Source(&report.text),
            &helpers,
            runner
        ),
        expected
    );
}

fn inherited_static_invoke(bytes: &[u8]) -> (u32, u16) {
    let facts = class_facts(bytes, &mut task_budget(&[]).unwrap()).unwrap();
    let method = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"probe")
        .unwrap();
    let code = method_code_facts(bytes, method, &mut task_budget(&[]).unwrap()).unwrap();
    let invoke = code
        .instructions
        .iter()
        .find(|instruction| instruction.opcode == 0xb8)
        .unwrap();
    let index = invoke.constant_pool_index.unwrap();
    let CpEntryKind::MethodRef { owner, name, .. } =
        &cp_entry(&facts.constant_pool, index).unwrap().kind
    else {
        panic!("invoke static does not name a Methodref");
    };
    assert_eq!(owner.0, b"Alias");
    assert_eq!(name.0, b"pick");
    (invoke.bci, index)
}

/// The physical `getstatic`/`putstatic` of one static method: its BCI, CP index and raw
/// Fieldref owner/name/descriptor, read from the compiled caller's own bytes rather than assumed.
fn inherited_static_field(
    bytes: &[u8],
    method_name: &str,
    opcode: u8,
) -> (u32, u16, Vec<u8>, Vec<u8>, Vec<u8>) {
    let facts = class_facts(bytes, &mut task_budget(&[]).unwrap()).unwrap();
    let method = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == method_name.as_bytes())
        .unwrap();
    let code = method_code_facts(bytes, method, &mut task_budget(&[]).unwrap()).unwrap();
    let access = code
        .instructions
        .iter()
        .find(|instruction| instruction.opcode == opcode)
        .unwrap();
    let index = access.constant_pool_index.unwrap();
    let CpEntryKind::FieldRef {
        owner,
        name,
        descriptor,
        ..
    } = &cp_entry(&facts.constant_pool, index).unwrap().kind
    else {
        panic!("static field access does not name a Fieldref");
    };
    (
        access.bci,
        index,
        owner.0.clone(),
        name.0.clone(),
        descriptor.0.clone(),
    )
}

#[test]
fn inherited_generic_static_field_owner_is_reserved_for_read_and_write() {
    let parent = r#"
        import java.util.List;
        public class arg0 {
            public static List<String> items;
        }
    "#;
    let alias = "public class Alias extends arg0 {}";
    let caller = r#"
        import java.util.List;
        public class Caller {
            public static List<String> read(List<String> value) { return Alias.items; }
            public static void write(List<String> value) { Alias.items = value; }
        }
    "#;
    let compiled = compile_classes(&[("arg0", parent), ("Alias", alias), ("Caller", caller)]);
    let classes: Vec<(&str, &[u8])> = compiled
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    let caller_bytes = classes
        .iter()
        .find(|(name, _)| *name == "Caller")
        .map(|(_, bytes)| *bytes)
        .unwrap();
    let (read_bci, read_cp, read_owner, read_name, read_descriptor) =
        inherited_static_field(caller_bytes, "read", 0xb2);
    let (write_bci, write_cp, write_owner, write_name, write_descriptor) =
        inherited_static_field(caller_bytes, "write", 0xb3);
    assert_eq!(read_owner, b"Alias");
    assert_eq!(write_owner, b"Alias");
    assert_eq!(read_name, b"items");
    assert_eq!(write_name, b"items");
    assert_eq!(read_descriptor, b"Ljava/util/List;");
    assert_eq!(write_descriptor, read_descriptor);
    let essential = platform_class_source(
        &classes,
        "Caller",
        Some(&RecoveryEvidenceRequest::essential()),
    );
    let all = platform_class_source(&classes, "Caller", Some(&RecoveryEvidenceRequest::all()));
    assert_eq!(essential.text, all.text);
    let report = &all;

    let method = |name: &str| {
        report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == name.as_bytes())
            .unwrap()
    };
    let (read, write) = (method("read"), method("write"));
    let (
        ClassSourceOutcome::Recovered {
            report: raw_read, ..
        },
        ClassSourceOutcome::Recovered {
            report: raw_write, ..
        },
    ) = (&read.outcome, &write.outcome)
    else {
        panic!(
            "read/write were not recovered: {:?} {:?}",
            read.outcome, write.outcome
        );
    };
    assert_eq!(
        raw_read.evidence.state(RecoveryEvidenceKind::SourceMap),
        EvidenceState::Complete
    );
    assert_eq!(
        raw_write.evidence.state(RecoveryEvidenceKind::SourceMap),
        EvidenceState::Complete
    );

    // The All source map ties each physical instruction's own BCI and physical caller method to
    // one segment of the ordinary body spelling the raw pool owner. The FieldRecord at the same
    // BCI restates the raw Fieldref the compiled bytes name (owner, name, descriptor), so the
    // chain is: bytecode instruction (BCI, CP index) → FieldRecord → source segment at that BCI.
    let segments = |raw: &RecoveryReport, bci: u32| {
        raw.source_map
            .of_bci(bci)
            .iter()
            .map(|segment| {
                let primary = segment.origin().primary();
                (
                    segment.text(&raw.text).to_owned(),
                    primary.bci(),
                    primary.cp(),
                    primary.method().map(|method| method.name.0.clone()),
                )
            })
            .collect::<Vec<_>>()
    };
    for (raw, identity, bci, cp, access, raw_name, raw_descriptor) in [
        (
            raw_read,
            &read.item.identity,
            read_bci,
            read_cp,
            "read",
            &read_name,
            &read_descriptor,
        ),
        (
            raw_write,
            &write.item.identity,
            write_bci,
            write_cp,
            "write",
            &write_name,
            &write_descriptor,
        ),
    ] {
        let record = raw
            .fields
            .iter()
            .find(|record| record.bci == bci)
            .unwrap_or_else(|| panic!("no field record at BCI {bci}: {:?}", raw.fields));
        assert!(record.presented && record.is_static && record.refusal.is_none());
        assert_eq!(record.access, access);
        assert_eq!(record.raw_owner.0, b"Alias");
        assert_eq!(record.raw_name.0, raw_name.as_slice());
        assert_eq!(record.raw_descriptor.0, raw_descriptor.as_slice());
        assert!(
            raw.source_map.of_bci(bci).iter().any(|segment| {
                let primary = segment.origin().primary();
                primary.bci() == bci
                    && primary.cp() == Some(cp)
                    && primary.method() == Some(identity)
                    && segment.text(&raw.text).contains("Alias")
            }),
            "All source map must tie BCI {bci} CP #{cp} to the raw owner of the physical caller: {:?}",
            segments(raw, bci)
        );
    }
    assert!(
        raw_read.text.contains("return Alias.items;"),
        "ordinary read must keep the pool owner: {}",
        raw_read.text
    );
    assert!(
        raw_write.text.contains("Alias.items = arg0_2;"),
        "ordinary write must keep the pool owner and the shared parameter name: {}",
        raw_write.text
    );

    // Both programs share one name table: the declaring type `arg0` is reserved for the generic
    // bodies, so the default parameter names move; the ordinary body still spells `Alias`.
    assert!(
        report.text.contains(
            "public static java.util.List<java.lang.String> read(java.util.List<java.lang.String> arg0_2)"
        ) && report.text.contains("return arg0.items;"),
        "generic read must spell the declaring type and rename the parameter: {}",
        report.text
    );
    assert!(
        report
            .text
            .contains("public static void write(java.util.List<java.lang.String> arg0_2)")
            && report.text.contains("arg0.items = arg0_2;"),
        "generic write must spell the declaring type and rename the parameter: {}",
        report.text
    );
    assert!(
        !report.text.contains("<String> arg0)") && !report.text.contains("items = arg0;"),
        "the parameter must not capture the declaring type: {}",
        report.text
    );
    assert!(
        !report.text.contains("Alias.items"),
        "declared projection must not keep the pool owner for the generic bodies: {}",
        report.text
    );

    let runner = r#"
        import java.util.ArrayList;
        import java.util.List;
        public class OrdinaryReflectionRunner {
            public static void main(String[] args) {
                List<String> initial = new ArrayList<String>();
                initial.add("initial");
                arg0.items = initial;
                System.out.println(Caller.read(null) == initial);
                List<String> changed = new ArrayList<String>();
                changed.add("changed");
                Caller.write(changed);
                System.out.println(arg0.items == changed);
                System.out.println(Caller.read(initial).get(0));
                Caller.write(null);
                System.out.println(arg0.items == null);
            }
        }
    "#;
    let helpers: Vec<(&str, &[u8])> = classes
        .iter()
        .copied()
        .filter(|(name, _)| *name != "Caller")
        .collect();
    let expected = run_caller(
        "Caller",
        CallerPlacement::Class(caller_bytes),
        &helpers,
        runner,
    );
    assert_eq!(expected, "true\ntrue\nchanged\ntrue\n");
    assert_eq!(
        run_caller(
            "Caller",
            CallerPlacement::Source(&report.text),
            &helpers,
            runner
        ),
        expected
    );
}
