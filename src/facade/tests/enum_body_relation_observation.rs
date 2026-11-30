use super::*;
use crate::class_source::ClassSourceEnumConstantProof;
use std::cell::RefCell;

struct Observation {
    request: *const ClassSourceRequest,
    capture: Option<ObservationRecord>,
}

struct ObservationRecord {
    definition: PhysicalDefinitionId,
    relations: Vec<PendingEnumConstantBodyRelation>,
    enum_constant_proof: ClassSourceEnumConstantProof,
    enum_constructor_signatures: jarde_java::class_unit::EnumConstructorSignatures,
}

thread_local! {
    static OBSERVATION: RefCell<Option<Observation>> = const { RefCell::new(None) };
}

struct Scope(Option<Observation>);

impl Drop for Scope {
    fn drop(&mut self) {
        OBSERVATION.with(|slot| slot.replace(self.0.take()));
    }
}

/// The root's report, its pending enum body relations and its full final enum proof state,
/// each recorded once by the preparation that ran under the root's own request.
pub(crate) fn observe(
    request: &ClassSourceRequest,
    run: impl FnOnce(&ClassSourceRequest) -> ClassSourceReport,
) -> (
    ClassSourceReport,
    Vec<PendingEnumConstantBodyRelation>,
    ClassSourceEnumConstantProof,
) {
    let (report, record) = observe_request(request, run);
    let record = settled_record(&report, record);
    (report, record.relations, record.enum_constant_proof)
}

/// [`observe`] beside the enum-constructor `Signature` facts the same preparation recorded for
/// its own method table rows, for the tests that replay that class's enum source projection.
pub(crate) fn observe_with_enum_constructor_signatures(
    request: &ClassSourceRequest,
    run: impl FnOnce(&ClassSourceRequest) -> ClassSourceReport,
) -> (
    ClassSourceReport,
    Vec<PendingEnumConstantBodyRelation>,
    ClassSourceEnumConstantProof,
    jarde_java::class_unit::EnumConstructorSignatures,
) {
    let (report, record) = observe_request(request, run);
    let record = settled_record(&report, record);
    (
        report,
        record.relations,
        record.enum_constant_proof,
        record.enum_constructor_signatures,
    )
}

pub(crate) fn observe_outcome(
    request: &ClassSourceRequest,
    run: impl FnOnce(&ClassSourceRequest) -> Result<OperationOutcome<ClassSourceReport>>,
) -> Result<OperationOutcome<(ClassSourceReport, ClassSourceEnumConstantProof)>> {
    let (outcome, record) = observe_request(request, run);
    Ok(match outcome? {
        OperationOutcome::Performed(report) => {
            let record = settled_record(&report, record);
            OperationOutcome::Performed((report, record.enum_constant_proof))
        }
        OperationOutcome::Ambiguous(candidates) => OperationOutcome::Ambiguous(candidates),
        OperationOutcome::Incomplete(candidates) => OperationOutcome::Incomplete(candidates),
    })
}

fn observe_request<T>(
    request: &ClassSourceRequest,
    run: impl FnOnce(&ClassSourceRequest) -> T,
) -> (T, Option<ObservationRecord>) {
    let _scope = Scope(OBSERVATION.with(|slot| {
        slot.replace(Some(Observation {
            request: std::ptr::from_ref(request),
            capture: None,
        }))
    }));
    let outcome = run(request);
    let record = OBSERVATION.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .expect("the observation scope is installed")
            .capture
            .take()
    });
    (outcome, record)
}

fn settled_record(
    report: &ClassSourceReport,
    record: Option<ObservationRecord>,
) -> ObservationRecord {
    let record =
        record.expect("class source reported without settling the observed root's enum proof");
    assert_eq!(record.definition, report.class);
    record
}

pub(super) fn record(
    request: &ClassSourceRequest,
    definition: &PhysicalDefinitionId,
    relations: Vec<PendingEnumConstantBodyRelation>,
    enum_constant_proof: &ClassSourceEnumConstantProof,
    enum_constructor_signatures: &jarde_java::class_unit::EnumConstructorSignatures,
) {
    OBSERVATION.with(|slot| {
        let mut slot = slot.borrow_mut();
        // The public entry passes the original root request to preparation. Recursive
        // class-source calls use their own requests, even for the same internal name.
        if let Some(observation) = slot.as_mut()
            && std::ptr::eq(observation.request, request)
        {
            assert!(observation.capture.is_none(), "the root was prepared twice");
            observation.capture = Some(ObservationRecord {
                definition: definition.clone(),
                relations,
                enum_constant_proof: enum_constant_proof.clone(),
                enum_constructor_signatures: enum_constructor_signatures.clone(),
            });
        }
    });
}
