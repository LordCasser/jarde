use super::*;

fn method_reference(owner: &[u8], name: &[u8], descriptor: &[u8]) -> RawMethodReference {
    RawMethodReference {
        owner: jarde_reader::model::JvmBytes(owner.to_vec()),
        name: jarde_reader::model::JvmBytes(name.to_vec()),
        descriptor: jarde_reader::model::JvmBytes(descriptor.to_vec()),
    }
}

#[test]
fn direct_invocation_and_ldc_handle_refuse_the_exact_physical_helper() {
    let helper = method_reference(b"p/Subject", b"lambda$arrayCtor$0", b"(I)[I");
    let mut scan = ArrayHelperUseScan::default();
    scan.direct_calls.push(helper.clone());
    assert!(array_helper_has_direct_use(
        &helper,
        std::slice::from_ref(&scan)
    ));

    scan.direct_calls.clear();
    scan.ldc_handles.push(helper.clone());
    assert!(array_helper_has_direct_use(
        &helper,
        std::slice::from_ref(&scan)
    ));

    scan.ldc_handles[0].descriptor = jarde_reader::model::JvmBytes(b"(J)[I".to_vec());
    assert!(!array_helper_has_direct_use(
        &helper,
        std::slice::from_ref(&scan)
    ));
}
