use super::*;

fn physical_method() -> PhysicalMethodId {
    PhysicalMethodId {
        owner: jarde_reader::model::PhysicalDefinitionId {
            location: jarde_reader::model::PhysicalClassLocation::StandaloneRoot {
                snapshot: jarde_reader::model::SnapshotId("fixture".to_owned()),
            },
            class_bytes: jarde_reader::model::ClassBytesId {
                digest: jarde_reader::model::Digest("00".repeat(32)),
                length: 1,
            },
            variant: jarde_reader::model::PhysicalVariant::Base,
        },
        name: jarde_reader::model::JvmBytes(b"make".to_vec()),
        descriptor: jarde_reader::model::JvmBytes(b"()LI;".to_vec()),
    }
}

fn allocation(bci: u32) -> jarde_java::report::AnonymousAllocationCandidate {
    jarde_java::report::AnonymousAllocationCandidate {
        #[cfg(feature = "test-support")]
        observation: jarde_java::observation::Token::candidate(),
        member: physical_method(),
        head_bci: bci,
        class: JvmBytes::from_unicode("Subject$1"),
        verified: true,
        constructor_bci: Some(bci + 3),
        argument_bcis: Vec::new(),
        argument_parameter_slots: Vec::new(),
    }
}

#[test]
fn two_sites_in_the_same_method_are_not_one_unique_allocation() {
    let method = physical_method();
    let scans = [(
        method.clone(),
        Some(jarde_java::report::AnonymousAllocationScan {
            #[cfg(feature = "test-support")]
            observation: jarde_java::observation::Token::candidate(),
            complete: true,
            allocations: vec![allocation(0), allocation(8)],
        }),
    )];
    assert!(
        unique_anonymous_allocation(&scans, std::slice::from_ref(&method), "Subject$1").is_none()
    );
}

#[test]
fn one_site_requires_a_complete_scan_and_verified_candidate() {
    let method = physical_method();
    let expected = std::slice::from_ref(&method);
    let complete = [(
        method.clone(),
        Some(jarde_java::report::AnonymousAllocationScan {
            #[cfg(feature = "test-support")]
            observation: jarde_java::observation::Token::candidate(),
            complete: true,
            allocations: vec![allocation(0)],
        }),
    )];
    assert_eq!(
        unique_anonymous_allocation(&complete, expected, "Subject$1").map(|site| site.head_bci),
        Some(0)
    );

    let incomplete = [(
        method.clone(),
        Some(jarde_java::report::AnonymousAllocationScan {
            #[cfg(feature = "test-support")]
            observation: jarde_java::observation::Token::candidate(),
            complete: false,
            allocations: vec![allocation(0)],
        }),
    )];
    assert!(unique_anonymous_allocation(&incomplete, expected, "Subject$1").is_none());

    let mut refused = allocation(0);
    refused.verified = false;
    let unverified = [(
        method.clone(),
        Some(jarde_java::report::AnonymousAllocationScan {
            #[cfg(feature = "test-support")]
            observation: jarde_java::observation::Token::candidate(),
            complete: true,
            allocations: vec![refused],
        }),
    )];
    assert!(unique_anonymous_allocation(&unverified, expected, "Subject$1").is_none());

    let missing_method = PhysicalMethodId {
        name: jarde_reader::model::JvmBytes(b"other".to_vec()),
        ..method.clone()
    };
    assert!(
        unique_anonymous_allocation(&complete, &[method.clone(), missing_method], "Subject$1")
            .is_none()
    );
}
