use super::*;
use crate::facts::{CallTarget, InvokeKind};
use jarde_reader::model::{
    ClassBytesId, Digest, PhysicalClassLocation, PhysicalVariant, SnapshotId,
};
use jarde_reader::signature::{ClassType, ClassTypeSegment};

fn unlimited_annotation_test_limits() -> Limits {
    Limits {
        input_bytes: u64::MAX,
        archive_entries: u64::MAX,
        entry_bytes: u64::MAX,
        read_bytes: u64::MAX,
        class_bytes: u64::MAX,
        attribute_bytes: u64::MAX,
        code_bytes: u64::MAX,
        result_items: u64::MAX,
        output_bytes: u64::MAX,
        class_headers: u64::MAX,
        method_bodies: u64::MAX,
        ir_items: u64::MAX,
        ir_edges: u64::MAX,
        analysis_steps: u64::MAX,
        normalization_clones: u64::MAX,
        nested_depth: u64::MAX,
        dependency_depth: u64::MAX,
        elapsed_millis: u64::MAX,
    }
}

fn owner() -> PhysicalDefinitionId {
    PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: SnapshotId("gc07-overload-proof".to_owned()),
        },
        class_bytes: ClassBytesId {
            digest: Digest("gc07-overload-proof".to_owned()),
            length: 0,
        },
        variant: PhysicalVariant::Base,
    }
}

fn method_header(name: &[u8], descriptor: &[u8], access_flags: u16) -> MemberHeader {
    let jvm_string = |raw: &[u8]| {
        serde_json::from_value::<jarde_reader::model::JvmString>(serde_json::json!({
            "raw": raw,
            "utf16": raw.iter().map(|byte| *byte as u16).collect::<Vec<_>>(),
            "escaped": String::from_utf8_lossy(raw),
        }))
        .expect("test JVM string is valid")
    };
    MemberHeader {
        name: jvm_string(name),
        descriptor: jvm_string(descriptor),
        access_flags,
        attributes: Vec::new(),
    }
}

fn invoke_use(
    caller: &PhysicalMethodId,
    owner: &[u8],
    name: &[u8],
    descriptor: &[u8],
) -> SameClassInvokeUse {
    SameClassInvokeUse {
        caller: "relay(Ljava/lang/Number;)V".to_owned(),
        physical_caller: caller.clone(),
        bci: 7,
        opcode: 0xb6,
        owner: owner.to_vec(),
        name: name.to_vec(),
        descriptor: descriptor.to_vec(),
        argument_values: Vec::new(),
        receiver_value: None,
        result_value: None,
        argument_value_facts: Vec::new(),
        receiver_value_fact: None,
        result_value_fact: None,
        ssa_operands_complete: false,
        constructor_receiver: None,
    }
}

#[test]
fn same_class_binding_defers_only_closed_same_arity_overload_competition() {
    let owner_id = owner();
    let caller = caller(&owner_id);
    let class = b"p/Bound".to_vec();
    let methods = [
        method_header(b"pick", b"(Ljava/lang/Object;)V", ACC_PUBLIC),
        method_header(b"pick", b"(Ljava/lang/String;)V", ACC_PUBLIC),
    ];
    let invoke = invoke_use(&caller, &class, b"pick", b"(Ljava/lang/Object;)V");
    let complete = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&invoke),
        field_uses: &[],
        member_refs: &[],
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            0,
            &complete,
            &mut budget,
        )
        .expect("closed overload competition is a deferred proof"),
        SameClassBinding::OverloadPending,
    );

    let no_incoming = SameClassUseFacts {
        complete: true,
        invokes: &[],
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            0,
            &no_incoming,
            &mut budget,
        )
        .expect("unused overload has no call-site proof"),
        SameClassBinding::Unproved,
    );

    let incomplete = SameClassUseFacts {
        complete: false,
        invokes: std::slice::from_ref(&invoke),
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            0,
            &incomplete,
            &mut budget,
        )
        .expect("incomplete inventory remains a refusal"),
        SameClassBinding::Unproved,
    );

    let unresolved = invoke_use(&caller, &class, b"pick", b"(Ljava/lang/Number;)V");
    let unknown_use = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&unresolved),
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            0,
            &unknown_use,
            &mut budget,
        )
        .expect("unexplained sibling target remains a refusal"),
        SameClassBinding::Unproved,
    );
}

#[test]
fn same_class_binding_defers_unreferenced_generic_sibling_for_real_same_arity_target() {
    let owner_id = owner();
    let caller = caller(&owner_id);
    let class = b"p/BoundOverload".to_vec();
    let methods = [
        method_header(b"pick", b"(Ljava/lang/Number;)V", ACC_PUBLIC),
        method_header(b"pick", b"(Ljava/lang/Comparable;)V", ACC_PUBLIC),
    ];
    // The real bytecode target is pick(Number). The generic sibling erases to Comparable
    // and has no direct invoke, but it still participates in source overload resolution.
    let invoked = invoke_use(&caller, &class, b"pick", b"(Ljava/lang/Number;)V");
    let facts = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&invoked),
        field_uses: &[],
        member_refs: &[],
    };
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            1,
            &facts,
            &mut budget,
        )
        .expect("closed competing header is deferred for the overload proof"),
        SameClassBinding::OverloadPending,
    );
}

#[test]
fn same_class_binding_keeps_unclosed_overload_inventories_unproved() {
    let owner_id = owner();
    let caller = caller(&owner_id);
    let class = b"p/BoundOverload".to_vec();
    let methods = [
        method_header(b"pick", b"(Ljava/lang/Number;)V", ACC_PUBLIC),
        method_header(b"pick", b"(Ljava/lang/Comparable;)V", ACC_PUBLIC),
    ];
    let mut budget = Budget::new(unlimited_annotation_test_limits());

    let no_same_name_invoke = SameClassUseFacts {
        complete: true,
        invokes: &[],
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            1,
            &no_same_name_invoke,
            &mut budget,
        )
        .expect("an unused overload set is refused"),
        SameClassBinding::Unproved,
    );

    let invoked = invoke_use(&caller, &class, b"pick", b"(Ljava/lang/Number;)V");
    let closed_calls = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&invoked),
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Number"),
            &[],
            &methods,
            1,
            &closed_calls,
            &mut budget,
        )
        .expect("a non-Object parent leaves external overloads open"),
        SameClassBinding::Unproved,
    );
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[b"java/io/Serializable".to_vec()],
            &methods,
            1,
            &closed_calls,
            &mut budget,
        )
        .expect("implemented interfaces leave external overloads open"),
        SameClassBinding::Unproved,
    );
    let member_ref = SameClassMemberRef {
        owner: class.clone(),
        name: b"pick".to_vec(),
        descriptor: b"(Ljava/lang/Number;)V".to_vec(),
        method: true,
        source: crate::class_unit::channels::generic_decl::MemberRefSource::LdcMethodHandle,
    };
    let non_body_reference = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&invoked),
        field_uses: &[],
        member_refs: std::slice::from_ref(&member_ref),
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            1,
            &non_body_reference,
            &mut budget,
        )
        .expect("non-body method references are not source overload proof"),
        SameClassBinding::Unproved,
    );

    for (owner, descriptor, opcode) in [
        (&class[..], &b"(Ljava/io/Serializable;)V"[..], 0xb6),
        (&b"p/Foreign"[..], &b"(Ljava/lang/Number;)V"[..], 0xb6),
        (&class[..], &b"(Ljava/lang/Number;)V"[..], 0xb8),
    ] {
        let mut invoke = invoke_use(&caller, owner, b"pick", descriptor);
        invoke.opcode = opcode;
        let facts = SameClassUseFacts {
            complete: true,
            invokes: std::slice::from_ref(&invoke),
            field_uses: &[],
            member_refs: &[],
        };
        assert_eq!(
            prove_same_class_method_binding(
                &class,
                Some(b"java/lang/Object"),
                &[],
                &methods,
                1,
                &facts,
                &mut budget,
            )
            .expect("unexplained, foreign, or opcode-inconsistent use is refused"),
            SameClassBinding::Unproved,
        );
    }

    let duplicate = [
        method_header(b"pick", b"(Ljava/lang/Number;)V", ACC_PUBLIC),
        method_header(b"pick", b"(Ljava/lang/Comparable;)V", ACC_PUBLIC),
        method_header(b"pick", b"(Ljava/lang/Comparable;)V", ACC_PUBLIC),
    ];
    let invoked = invoke_use(&caller, &class, b"pick", b"(Ljava/lang/Number;)V");
    let facts = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&invoked),
        field_uses: &[],
        member_refs: &[],
    };
    assert_eq!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &duplicate,
            1,
            &facts,
            &mut budget,
        )
        .expect("ambiguous physical declaration is refused"),
        SameClassBinding::Unproved,
    );

    for bad_flags in [ACC_PUBLIC | ACC_VARARGS, ACC_PUBLIC | 0x0040] {
        let bad = [
            method_header(b"pick", b"(Ljava/lang/Number;)V", ACC_PUBLIC),
            method_header(b"pick", b"(Ljava/lang/Comparable;)V", bad_flags),
        ];
        assert_eq!(
            prove_same_class_method_binding(
                &class,
                Some(b"java/lang/Object"),
                &[],
                &bad,
                1,
                &facts,
                &mut budget,
            )
            .expect("varargs and bridge competitors are refused"),
            SameClassBinding::Unproved,
        );
    }
}

#[test]
fn same_class_binding_propagates_budget_and_cancellation() {
    let owner_id = owner();
    let caller = caller(&owner_id);
    let class = b"p/BoundOverload".to_vec();
    let methods = [
        method_header(b"pick", b"(Ljava/lang/Number;)V", ACC_PUBLIC),
        method_header(b"pick", b"(Ljava/lang/Comparable;)V", ACC_PUBLIC),
    ];
    let invoked = invoke_use(&caller, &class, b"pick", b"(Ljava/lang/Number;)V");
    let facts = SameClassUseFacts {
        complete: true,
        invokes: std::slice::from_ref(&invoked),
        field_uses: &[],
        member_refs: &[],
    };
    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 0;
    let mut exhausted = Budget::new(limits);
    assert!(matches!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            1,
            &facts,
            &mut exhausted,
        ),
        Err(Error::BudgetExceeded {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            ..
        })
    ));

    let token = jarde_reader::budget::CancellationToken::new();
    token.cancel();
    let mut cancelled = Budget::with_cancellation_token(unlimited_annotation_test_limits(), token);
    assert!(matches!(
        prove_same_class_method_binding(
            &class,
            Some(b"java/lang/Object"),
            &[],
            &methods,
            1,
            &facts,
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
}

fn class_type(name: &[u8]) -> SignatureType {
    SignatureType::Class(ClassType {
        segments: vec![ClassTypeSegment {
            binary_name: name.to_vec(),
            arguments: Vec::new(),
        }],
    })
}

fn number_comparable_parameter(name: &[u8]) -> TypeParameter {
    TypeParameter {
        name: name.to_vec(),
        class_bound: Some(class_type(b"java/lang/Number")),
        interface_bounds: vec![SignatureType::Class(ClassType {
            segments: vec![ClassTypeSegment {
                binary_name: b"java/lang/Comparable".to_vec(),
                arguments: vec![TypeArgument::Exact(SignatureType::TypeVariable(
                    name.to_vec(),
                ))],
            }],
        })],
    }
}

fn number_parameter(name: &[u8]) -> TypeParameter {
    TypeParameter {
        name: name.to_vec(),
        class_bound: Some(class_type(b"java/lang/Number")),
        interface_bounds: Vec::new(),
    }
}

fn caller(owner: &PhysicalDefinitionId) -> PhysicalMethodId {
    PhysicalMethodId {
        owner: owner.clone(),
        name: jarde_reader::model::JvmBytes(b"relay".to_vec()),
        descriptor: jarde_reader::model::JvmBytes(b"(Ljava/lang/Number;)V".to_vec()),
    }
}

fn candidate(
    owner: &PhysicalDefinitionId,
    name: &[u8],
    descriptor: &[u8],
    parameters: Vec<SignatureType>,
    method_parameters: Vec<TypeParameter>,
) -> SameClassOverloadCandidate {
    SameClassOverloadCandidate {
        method: PhysicalMethodId {
            owner: owner.clone(),
            name: jarde_reader::model::JvmBytes(name.to_vec()),
            descriptor: jarde_reader::model::JvmBytes(descriptor.to_vec()),
        },
        owner: b"p/Bound".to_vec(),
        descriptor: descriptor.to_vec(),
        access_flags: ACC_PUBLIC,
        parameters,
        method_parameters,
        source_writable: true,
    }
}

fn source(
    caller: &PhysicalMethodId,
    variable: &[u8],
    binders: Vec<TypeParameter>,
) -> SameClassOverloadActual {
    SameClassOverloadActual {
        source: Some(SameClassGenericArgumentSource {
            caller: caller.clone(),
            origin: SameClassGenericArgumentOrigin::Formal { slot: 1 },
            source_type: SignatureType::TypeVariable(variable.to_vec()),
            caller_method_parameters: binders,
        }),
        null_literal: false,
    }
}

fn primitive_source(
    caller: &PhysicalMethodId,
    slot: u16,
    descriptor: u8,
) -> SameClassOverloadActual {
    SameClassOverloadActual {
        source: Some(SameClassGenericArgumentSource {
            caller: caller.clone(),
            origin: SameClassGenericArgumentOrigin::Formal { slot },
            source_type: SignatureType::Base(descriptor),
            caller_method_parameters: Vec::new(),
        }),
        null_literal: false,
    }
}

fn invoke(
    caller: &PhysicalMethodId,
    class_parameters: &[TypeParameter],
    class_scope: &[TypeParameterErasure],
    target_descriptor: &str,
    actuals: &[SameClassOverloadActual],
    overloads: &[SameClassOverloadCandidate],
    complete: bool,
) -> Option<Vec<crate::report::ClassSourceInvokeArgumentCast>> {
    let target = CallTarget::new(
        InvokeKind::Virtual,
        "p/Bound",
        "pick",
        target_descriptor,
        false,
    );
    prove_same_class_overload_argument_upcasts(
        b"p/Bound",
        Some(b"java/lang/Object"),
        &[],
        class_scope,
        class_parameters,
        caller,
        &target,
        17,
        complete,
        actuals,
        overloads,
        &mut Budget::new(unlimited_annotation_test_limits()),
    )
    .expect("the overload proof is bounded")
}

#[test]
fn bound_overload_casts_only_to_the_physical_targets_explicit_number_bound() {
    let owner = owner();
    let caller = caller(&owner);
    let parameter = number_comparable_parameter(b"T");
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let target = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Number;)V",
        vec![class_type(b"java/lang/Number")],
        Vec::new(),
    );
    let comparable = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Comparable;)V",
        vec![class_type(b"java/lang/Comparable")],
        Vec::new(),
    );
    let object = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Object;)V",
        vec![class_type(b"java/lang/Object")],
        Vec::new(),
    );
    let actuals = [source(&caller, b"T", Vec::new())];
    let overloads = [target, comparable, object];
    let edits = invoke(
        &caller,
        &[parameter],
        &scope,
        "(Ljava/lang/Number;)V",
        &actuals,
        &overloads,
        true,
    )
    .expect("the complete closed overload set is provable");
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].call_bci, 17);
    assert_eq!(edits[0].argument_index, 0);
    assert_eq!(edits[0].opcode, 0xb6);
    assert_eq!(
        edits[0].ty,
        crate::ast::Type::Reference("java.lang.Number".to_owned())
    );
}

#[test]
fn wide_second_argument_keeps_its_descriptor_position_when_casting_first() {
    let owner = owner();
    let caller = PhysicalMethodId {
        owner: owner.clone(),
        name: jarde_reader::model::JvmBytes(b"relay".to_vec()),
        descriptor: jarde_reader::model::JvmBytes(b"(Ljava/lang/Number;J)V".to_vec()),
    };
    let parameter = number_comparable_parameter(b"T");
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let number_long = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Number;J)V",
        vec![class_type(b"java/lang/Number"), SignatureType::Base(b'J')],
        Vec::new(),
    );
    let comparable_long = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Comparable;J)V",
        vec![
            class_type(b"java/lang/Comparable"),
            SignatureType::Base(b'J'),
        ],
        Vec::new(),
    );
    let object_long = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Object;J)V",
        vec![class_type(b"java/lang/Object"), SignatureType::Base(b'J')],
        Vec::new(),
    );
    let actuals = [
        source(&caller, b"T", Vec::new()),
        primitive_source(&caller, 2, b'J'),
    ];
    let edits = invoke(
        &caller,
        &[parameter],
        &scope,
        "(Ljava/lang/Number;J)V",
        &actuals,
        &[number_long, comparable_long, object_long],
        true,
    )
    .expect("both descriptor parameters close the same physical call");
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].argument_index, 0);
}

#[test]
fn plain_upper_bound_is_already_unique_and_same_name_string_is_closed_negative() {
    let owner = owner();
    let caller = caller(&owner);
    let parameter = number_parameter(b"T");
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let number = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Number;)V",
        vec![class_type(b"java/lang/Number")],
        Vec::new(),
    );
    let object = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Object;)V",
        vec![class_type(b"java/lang/Object")],
        Vec::new(),
    );
    let actuals = [source(&caller, b"T", Vec::new())];
    assert_eq!(
        invoke(
            &caller,
            std::slice::from_ref(&parameter),
            &scope,
            "(Ljava/lang/Number;)V",
            &actuals,
            &[number.clone(), object.clone()],
            true,
        ),
        Some(Vec::new())
    );

    let string = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/String;)V",
        vec![class_type(b"java/lang/String")],
        Vec::new(),
    );
    assert_eq!(
        invoke(
            &caller,
            &[parameter],
            &scope,
            "(Ljava/lang/Number;)V",
            &actuals,
            &[number, string, object],
            true,
        ),
        Some(Vec::new())
    );
}

#[test]
fn same_name_overload_uses_unbounded_typevar_and_does_not_narrow_to_string() {
    let owner = owner();
    let caller = caller(&owner);
    let parameter = TypeParameter {
        name: b"T".to_vec(),
        class_bound: Some(class_type(b"java/lang/Object")),
        interface_bounds: Vec::new(),
    };
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Object;".to_vec(),
    }];
    let object = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Object;)V",
        vec![class_type(b"java/lang/Object")],
        Vec::new(),
    );
    let string = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/String;)V",
        vec![class_type(b"java/lang/String")],
        Vec::new(),
    );
    assert_eq!(
        invoke(
            &caller,
            &[parameter],
            &scope,
            "(Ljava/lang/Object;)V",
            &[source(&caller, b"T", Vec::new())],
            &[object, string],
            true,
        ),
        Some(Vec::new()),
        "an unbounded T widens to Object and is not assignable to String"
    );
}

#[test]
fn unknown_typevar_bound_is_not_negative_evidence_for_an_overload() {
    let owner = owner();
    let caller = caller(&owner);
    let parameter = TypeParameter {
        name: b"T".to_vec(),
        class_bound: Some(class_type(b"foreign/Unknown")),
        interface_bounds: Vec::new(),
    };
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Lforeign/Unknown;".to_vec(),
    }];
    let object = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Object;)V",
        vec![class_type(b"java/lang/Object")],
        Vec::new(),
    );
    let other = candidate(
        &owner,
        b"pick",
        b"(Lforeign/MaybeNumber;)V",
        vec![class_type(b"foreign/MaybeNumber")],
        Vec::new(),
    );
    assert_eq!(
        invoke(
            &caller,
            &[parameter],
            &scope,
            "(Ljava/lang/Object;)V",
            &[source(&caller, b"T", Vec::new())],
            &[object, other],
            true,
        ),
        None,
        "an unresolved bound/candidate relation cannot be called inapplicable"
    );
}

#[test]
fn distinct_type_variables_are_not_assumed_incompatible() {
    let method_parameters = [TypeParameter {
        name: b"U".to_vec(),
        class_bound: Some(SignatureType::TypeVariable(b"T".to_vec())),
        interface_bounds: Vec::new(),
    }];
    let class_parameters = [TypeParameter {
        name: b"T".to_vec(),
        class_bound: Some(class_type(b"java/lang/Object")),
        interface_bounds: Vec::new(),
    }];
    let class_scope = [TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Object;".to_vec(),
    }];
    let mut budget = Budget::new(unlimited_annotation_test_limits());
    assert_eq!(
        overload_source_type_assignable(
            &SignatureType::TypeVariable(b"U".to_vec()),
            &SignatureType::TypeVariable(b"T".to_vec()),
            &method_parameters,
            &class_scope,
            &class_parameters,
            &mut budget,
            0,
        )
        .expect("bounded type-variable comparison is charged"),
        None,
        "U extends T is related by its bound and cannot be called inapplicable"
    );
}

#[test]
fn overload_proof_propagates_budget_exhaustion_and_cancellation() {
    let owner = owner();
    let caller = caller(&owner);
    let target = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Number;)V",
        vec![class_type(b"java/lang/Number")],
        Vec::new(),
    );
    let actuals = [source(&caller, b"T", Vec::new())];
    let parameters = [number_parameter(b"T")];
    let scope = [TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let mut limits = unlimited_annotation_test_limits();
    limits.analysis_steps = 0;
    let mut exhausted = Budget::new(limits);
    assert!(matches!(
        prove_same_class_overload_argument_upcasts(
            b"p/Bound",
            Some(b"java/lang/Object"),
            &[],
            &scope,
            &parameters,
            &caller,
            &CallTarget::new(
                InvokeKind::Virtual,
                "p/Bound",
                "pick",
                "(Ljava/lang/Number;)V",
                false,
            ),
            17,
            true,
            &actuals,
            std::slice::from_ref(&target),
            &mut exhausted,
        ),
        Err(Error::BudgetExceeded { .. })
    ));

    let token = jarde_reader::budget::CancellationToken::new();
    token.cancel();
    let mut cancelled = Budget::with_cancellation_token(unlimited_annotation_test_limits(), token);
    assert!(matches!(
        prove_same_class_overload_argument_upcasts(
            b"p/Bound",
            Some(b"java/lang/Object"),
            &[],
            &scope,
            &parameters,
            &caller,
            &CallTarget::new(
                InvokeKind::Virtual,
                "p/Bound",
                "pick",
                "(Ljava/lang/Number;)V",
                false,
            ),
            17,
            true,
            &actuals,
            &[target],
            &mut cancelled,
        ),
        Err(Error::Cancelled { .. })
    ));
}

#[test]
fn callee_method_binder_is_substituted_and_unknown_user_hierarchy_refuses() {
    let owner = owner();
    let caller = caller(&owner);
    let class_parameter = number_parameter(b"T");
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let generic_target = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Number;)V",
        vec![SignatureType::TypeVariable(b"U".to_vec())],
        vec![number_parameter(b"U")],
    );
    let object = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Object;)V",
        vec![class_type(b"java/lang/Object")],
        Vec::new(),
    );
    let actuals = [source(&caller, b"T", Vec::new())];
    assert_eq!(
        invoke(
            &caller,
            std::slice::from_ref(&class_parameter),
            &scope,
            "(Ljava/lang/Number;)V",
            &actuals,
            &[generic_target.clone(), object.clone()],
            true,
        ),
        Some(Vec::new())
    );

    let unknown = candidate(
        &owner,
        b"pick",
        b"(Lforeign/MaybeNumber;)V",
        vec![class_type(b"foreign/MaybeNumber")],
        Vec::new(),
    );
    assert_eq!(
        invoke(
            &caller,
            &[class_parameter],
            &scope,
            "(Ljava/lang/Number;)V",
            &actuals,
            &[generic_target, object, unknown],
            true,
        ),
        None,
        "unknown hierarchy facts cannot be treated as a negative applicability result"
    );
}

#[test]
fn incomplete_or_foreign_physical_inventories_never_pin_a_target() {
    let owner = owner();
    let caller = caller(&owner);
    let parameter = number_parameter(b"T");
    let scope = vec![TypeParameterErasure {
        name: b"T".to_vec(),
        descriptor: b"Ljava/lang/Number;".to_vec(),
    }];
    let target = candidate(
        &owner,
        b"pick",
        b"(Ljava/lang/Number;)V",
        vec![class_type(b"java/lang/Number")],
        Vec::new(),
    );
    let actuals = [source(&caller, b"T", Vec::new())];
    assert_eq!(
        invoke(
            &caller,
            std::slice::from_ref(&parameter),
            &scope,
            "(Ljava/lang/Number;)V",
            &actuals,
            std::slice::from_ref(&target),
            false,
        ),
        None
    );

    let mut foreign = target;
    foreign.owner = b"q/Other".to_vec();
    assert_eq!(
        invoke(
            &caller,
            &[parameter],
            &scope,
            "(Ljava/lang/Number;)V",
            &actuals,
            &[foreign],
            true,
        ),
        None
    );

    let object_named_target = CallTarget::new(
        InvokeKind::Virtual,
        "p/Bound",
        "equals",
        "(Ljava/lang/Number;)V",
        false,
    );
    assert!(
        prove_same_class_overload_argument_upcasts(
            b"p/Bound",
            Some(b"java/lang/Object"),
            &[],
            &scope,
            &[number_parameter(b"T")],
            &caller,
            &object_named_target,
            17,
            true,
            &actuals,
            &[candidate(
                &owner,
                b"equals",
                b"(Ljava/lang/Number;)V",
                vec![class_type(b"java/lang/Number")],
                Vec::new(),
            )],
            &mut Budget::new(unlimited_annotation_test_limits()),
        )
        .expect("Object method names are an ordinary refusal")
        .is_none(),
        "Object's inherited equals(Object) belongs to the source overload set"
    );
}
