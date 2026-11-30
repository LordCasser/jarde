//! Real classfile Signature facts over the recovery main path's declared arena
//! (`generic_types`). Propagation, member instantiation and every fail-closed control run
//! through `bind_declared_type`/`declared_supertype`/`declared_member_types` over the same
//! real custom and platform classfiles; no target bytecode is evaluated and no Engine/Builder
//! admission is claimed.

use crate::generic_types::{
    bind_declared_type, declared_member_types, declared_supertype, prove_declared_relations,
    spell_declared_type,
};
use crate::report::{DeclaredGenericMemberTypes, DeclaredGenericType, DeclaredGenericTypes};
use crate::source_proof::{DependencyResult, RecoveryHeaders, ReferenceClassHeader};
use jarde_jvm::resolver::ResolvedMemberRef;
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, CancellationToken, Limits};
use jarde_reader::classfile::{class_constant_pool, class_member_facts};
use jarde_reader::error::Error;
use jarde_reader::model::{
    ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
    SymbolRef,
};
use jarde_reader::signature::{
    ClassType, ClassTypeSegment, FieldSignature, SignatureType, TypeArgument, parse_field_signature,
};
use jarde_reader::view::LoaderId;
use std::collections::BTreeMap;

const CHILD: &[u8] =
    include_bytes!("../../tests/fixtures/s2b-signature-paths-r1/custom/CustomChild.class");
const MID: &[u8] = include_bytes!("../../tests/fixtures/s2b-signature-paths-r1/custom/Mid.class");
const PARENT: &[u8] =
    include_bytes!("../../tests/fixtures/s2b-signature-paths-r1/custom/Parent.class");
const STRING: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-bound-type-identities-r1/platform/java/lang/String.class"
);
const ARRAY_LIST: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/util/ArrayList.class"
);
const ABSTRACT_LIST: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/util/AbstractList.class"
);
const ABSTRACT_COLLECTION: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/util/AbstractCollection.class"
);
const LIST: &[u8] =
    include_bytes!("../../tests/fixtures/s2b-signature-paths-r1/platform/java/util/List.class");
const COLLECTION: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/util/Collection.class"
);
const ITERABLE: &[u8] =
    include_bytes!("../../tests/fixtures/s2b-signature-paths-r1/platform/java/lang/Iterable.class");
const OBJECT: &[u8] =
    include_bytes!("../../tests/fixtures/s2b-signature-paths-r1/platform/java/lang/Object.class");
const RANDOM_ACCESS: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/util/RandomAccess.class"
);
const CLONEABLE: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/lang/Cloneable.class"
);
const SERIALIZABLE: &[u8] = include_bytes!(
    "../../tests/fixtures/s2b-signature-paths-r1/platform/java/io/Serializable.class"
);

const APP: &str = "app";
const BOOT: &str = "bootstrap";

fn limits() -> Limits {
    Limits {
        input_bytes: 1 << 20,
        archive_entries: 100,
        entry_bytes: 1 << 20,
        read_bytes: 1 << 20,
        class_bytes: 1 << 20,
        attribute_bytes: 1 << 20,
        code_bytes: 1 << 20,
        result_items: 1 << 20,
        output_bytes: 1 << 20,
        class_headers: 32,
        method_bodies: 0,
        ir_items: 1 << 16,
        ir_edges: 1 << 16,
        analysis_steps: 1 << 16,
        normalization_clones: 0,
        nested_depth: 8,
        dependency_depth: 16,
        elapsed_millis: u64::MAX,
    }
}

fn header(bytes: &[u8], loader: &str) -> ReferenceClassHeader {
    let mut budget = Budget::new(limits());
    let facts = class_member_facts(bytes, &mut budget).expect("real class member facts decode");
    let pool = class_constant_pool(bytes, &budget).expect("real class constant pool decodes");
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("class bytes open as an artifact snapshot");
    let identity = PhysicalDefinitionId {
        location: PhysicalClassLocation::StandaloneRoot {
            snapshot: snapshot.id().clone(),
        },
        class_bytes: ClassBytesId {
            digest: Digest(blake3::hash(bytes).to_hex().to_string()),
            length: u64::try_from(bytes.len()).expect("fixture length fits"),
        },
        variant: PhysicalVariant::Base,
    };
    ReferenceClassHeader::from_facts(&facts, LoaderId(loader.to_owned()), identity)
        .expect("complete real class header")
        .with_generic_signatures(bytes, &facts.attributes, &pool, &mut budget)
        .expect("Signature parses and erasure matches descriptor/class header")
}

#[derive(Default)]
struct Headers {
    selected: BTreeMap<(String, Vec<u8>), ReferenceClassHeader>,
}

impl Headers {
    fn insert_as(&mut self, request_loader: &str, raw_name: &[u8], header: ReferenceClassHeader) {
        self.selected
            .insert((request_loader.to_owned(), raw_name.to_vec()), header);
    }

    fn get(&self, loader: &str, name: &[u8]) -> &ReferenceClassHeader {
        self.selected
            .get(&(loader.to_owned(), name.to_vec()))
            .expect("fixture selected header exists")
    }

    fn custom() -> Self {
        let mut headers = Self::default();
        for (name, bytes) in [
            (b"CustomChild".as_slice(), CHILD),
            (b"Mid", MID),
            (b"Parent", PARENT),
        ] {
            headers.insert_as(APP, name, header(bytes, APP));
        }
        // The declared arena binds every named type to a selected definition, so the custom
        // Signatures' platform references (Mid<String>, Parent<List<String>>, the erased
        // Object descriptors) are selected under the same app loader as their declarers.
        headers.insert_as(APP, b"java/lang/Object", header(OBJECT, APP));
        headers.insert_as(APP, b"java/util/List", header(LIST, APP));
        headers.insert_as(APP, b"java/lang/String", header(STRING, APP));
        headers
    }

    fn platform() -> Self {
        let mut headers = Self::default();
        // The original use selects ArrayList from the app loader; the hierarchy walk then
        // continues from each selected header's own bootstrap loader, the same app->boot
        // delegation the suite always modeled.
        let array_list = header(ARRAY_LIST, BOOT);
        headers.insert_as(APP, b"java/util/ArrayList", array_list.clone());
        headers.insert_as(BOOT, b"java/util/ArrayList", array_list);
        let string = header(STRING, BOOT);
        headers.insert_as(APP, b"java/lang/String", string.clone());
        headers.insert_as(BOOT, b"java/lang/String", string);
        for (name, bytes) in [
            (b"java/util/AbstractList".as_slice(), ABSTRACT_LIST),
            (b"java/util/AbstractCollection", ABSTRACT_COLLECTION),
            (b"java/util/List", LIST),
            (b"java/util/Collection", COLLECTION),
            (b"java/lang/Iterable", ITERABLE),
            (b"java/lang/Object", OBJECT),
            (b"java/util/RandomAccess", RANDOM_ACCESS),
            (b"java/lang/Cloneable", CLONEABLE),
            (b"java/io/Serializable", SERIALIZABLE),
        ] {
            headers.insert_as(BOOT, name, header(bytes, BOOT));
        }
        headers
    }
}

impl RecoveryHeaders for Headers {
    type Error = Error;

    fn caller_loader(&self) -> &LoaderId {
        static APP_LOADER: std::sync::OnceLock<LoaderId> = std::sync::OnceLock::new();
        APP_LOADER.get_or_init(|| LoaderId(APP.to_owned()))
    }

    fn selected_from(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<DependencyResult<ReferenceClassHeader>, Self::Error> {
        budget.poll()?;
        Ok(self
            .selected
            .get(&(initiating_loader.0.clone(), owner.to_vec()))
            .cloned()
            .map_or(DependencyResult::Missing, DependencyResult::Found))
    }

    fn selected_generic_from(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<DependencyResult<ReferenceClassHeader>, Self::Error> {
        self.selected_from(initiating_loader, owner, budget)
    }

    fn platform_unprovided(
        &mut self,
        _owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<bool, Self::Error> {
        budget.poll()?;
        Ok(true)
    }
}

fn class_type(signature: &[u8]) -> ClassType {
    let mut budget = Budget::new(limits());
    let FieldSignature {
        ty: SignatureType::Class(class),
    } = parse_field_signature(signature, &mut budget).expect("frozen exact class signature parses")
    else {
        panic!("expected class type signature")
    };
    class
}

/// This constructs a test-supplier declaration only. Production callers must use
/// RecoveryHeaders::resolve_member on the original resolved symbol and use site.
fn resolved_member(
    header: &ReferenceClassHeader,
    owner: &[u8],
    name: &[u8],
    descriptor: &[u8],
    method: bool,
) -> ResolvedMemberRef {
    let found =
        if method {
            header.methods.iter().any(|member| {
                member.name.raw().0 == name && member.descriptor.raw().0 == descriptor
            })
        } else {
            header.fields.iter().any(|member| {
                member.name.raw().0 == name && member.descriptor.raw().0 == descriptor
            })
        };
    assert!(found, "test member is present in the physical header");
    ResolvedMemberRef {
        loader: header.loader.clone(),
        definition: header.definition.clone(),
        member: if method {
            SymbolRef::Method {
                owner: JvmBytes(owner.to_vec()),
                name: JvmBytes(name.to_vec()),
                descriptor: JvmBytes(descriptor.to_vec()),
            }
        } else {
            SymbolRef::Field {
                owner: JvmBytes(owner.to_vec()),
                name: JvmBytes(name.to_vec()),
                descriptor: JvmBytes(descriptor.to_vec()),
            }
        },
    }
}

/// The declared arena resolves a supertype target by the original resolver's physical class
/// declaration, not by a binary name.
fn class_target(header: &ReferenceClassHeader, owner: &[u8]) -> ResolvedMemberRef {
    ResolvedMemberRef {
        loader: header.loader.clone(),
        definition: header.definition.clone(),
        member: SymbolRef::Class {
            owner: JvmBytes(owner.to_vec()),
        },
    }
}

fn class_type_argument(class: ClassType) -> TypeArgument {
    TypeArgument::Exact(SignatureType::Class(class))
}

fn method_signature<'a>(
    header: &'a ReferenceClassHeader,
    name: &[u8],
    descriptor: &[u8],
) -> &'a jarde_reader::signature::MethodSignature {
    let index = header
        .methods
        .iter()
        .position(|member| member.name.raw().0 == name && member.descriptor.raw().0 == descriptor)
        .expect("method descriptor exists in the real header");
    header
        .generic_signatures
        .as_ref()
        .expect("generic bundle exists")
        .methods[index]
        .as_ref()
        .map(|(signature, _proof)| signature)
        .expect("member has its own generic Signature")
}

fn bound_class(
    types: &mut DeclaredGenericTypes,
    signature: &[u8],
    loader: &str,
    headers: &mut Headers,
    budget: &mut Budget,
) -> usize {
    bind_declared_type(
        types,
        &SignatureType::Class(class_type(signature)),
        &LoaderId(loader.to_owned()),
        &[],
        headers,
        budget,
    )
    .expect("the selected headers resolve the declared source type")
    .found()
    .expect("the declared source type binds over the selected headers")
}

/// Assert the bound application is the expected class identity carrying the expected argument
/// nodes, mirroring the suite's previous application-syntax equality on physical identities.
fn assert_reference(
    types: &DeclaredGenericTypes,
    node: usize,
    header: &ReferenceClassHeader,
) -> Vec<usize> {
    let DeclaredGenericType::Reference {
        declaration,
        arguments,
    } = &types.types[node]
    else {
        panic!("the bound node is a reference to the selected definition")
    };
    assert_eq!(declaration.loader, header.loader);
    assert_eq!(declaration.definition, header.definition);
    arguments.clone()
}

#[test]
fn real_custom_and_platform_signatures_propagate_over_selected_physical_headers() {
    // Custom: CustomChild -> Mid<String> -> Parent<List<String>> over the same real custom
    // classfiles, reached through the recovery arena's hierarchy walk.
    let parent_header = header(PARENT, APP);
    let mut custom = Headers::custom();
    let mut budget = Budget::new(limits());
    let mut types = DeclaredGenericTypes::default();
    let source = bound_class(&mut types, b"LCustomChild;", APP, &mut custom, &mut budget);
    let supertype = declared_supertype(
        &mut types,
        source,
        &class_target(&parent_header, b"Parent"),
        &mut custom,
        &mut budget,
    )
    .expect("complete custom hierarchy walk");
    let DependencyResult::Found(parent_node) = supertype else {
        panic!("Child -> Mid -> Parent<List<String>> is established from real Signatures");
    };
    let arguments = assert_reference(&types, parent_node, &parent_header);
    let [list_node] = arguments.as_slice() else {
        panic!("Parent's single type argument is the substituted List<String>")
    };
    let list_arguments = assert_reference(&types, *list_node, custom.get(APP, b"java/util/List"));
    let [string_node] = list_arguments.as_slice() else {
        panic!("List's single type argument is the substituted String")
    };
    assert_reference(&types, *string_node, custom.get(APP, b"java/lang/String"));

    // The bound application still spells the same source form the previous syntax assertion
    // compared against LParent<Ljava/util/List<Ljava/lang/String;>;>;
    types.declaration = Some(class_target(
        custom.get(APP, b"CustomChild"),
        b"CustomChild",
    ));
    prove_declared_relations(&mut types, &mut custom, &mut budget).expect("relations complete");
    assert_eq!(
        spell_declared_type(&types, parent_node, &mut budget).unwrap(),
        Some("Parent<java.util.List<java.lang.String>>".to_owned()),
    );

    // Parent<T>'s field and get/set methods retain T from their own physical Signature attributes.
    let parent = header(PARENT, APP);
    let field_index = parent
        .fields
        .iter()
        .position(|field| field.name.raw().0 == b"field")
        .expect("Parent.field is in the classfile");
    assert_eq!(
        parent.generic_signatures.as_ref().unwrap().fields[field_index]
            .as_ref()
            .unwrap()
            .ty,
        SignatureType::TypeVariable(b"T".to_vec()),
    );
    let get = method_signature(&parent, b"get", b"()Ljava/lang/Object;");
    assert_eq!(get.result, Some(SignatureType::TypeVariable(b"T".to_vec())));
    let set = method_signature(&parent, b"set", b"(Ljava/lang/Object;)V");
    assert_eq!(
        set.parameters,
        vec![SignatureType::TypeVariable(b"T".to_vec())]
    );
    assert_eq!(set.result, None);

    // ArrayList<String> reaches List<String> through the pinned, real JDK 8 classfile closure.
    let mut platform = Headers::platform();
    let mut platform_budget = Budget::new(limits());
    let mut types = DeclaredGenericTypes::default();
    let source = bound_class(
        &mut types,
        b"Ljava/util/ArrayList<Ljava/lang/String;>;",
        APP,
        &mut platform,
        &mut platform_budget,
    );
    let list_header = platform.get(BOOT, b"java/util/List").clone();
    let supertype = declared_supertype(
        &mut types,
        source,
        &class_target(&list_header, b"java/util/List"),
        &mut platform,
        &mut platform_budget,
    )
    .expect("complete platform hierarchy walk");
    let DependencyResult::Found(list_node) = supertype else {
        panic!("ArrayList<String> -> List<String> is established from the selected JDK headers");
    };
    let arguments = assert_reference(&types, list_node, &list_header);
    let [string_node] = arguments.as_slice() else {
        panic!("List's single type argument is the substituted String")
    };
    assert_reference(
        &types,
        *string_node,
        platform.get(BOOT, b"java/lang/String"),
    );

    types.declaration = Some(class_target(
        platform.get(APP, b"java/util/ArrayList"),
        b"java/util/ArrayList",
    ));
    prove_declared_relations(&mut types, &mut platform, &mut platform_budget)
        .expect("relations complete");
    assert_eq!(
        spell_declared_type(&types, list_node, &mut platform_budget).unwrap(),
        Some("java.util.List<java.lang.String>".to_owned()),
    );

    let list = header(LIST, BOOT);
    let get = method_signature(&list, b"get", b"(I)Ljava/lang/Object;");
    assert_eq!(get.parameters, vec![SignatureType::Base(b'I')]);
    assert_eq!(get.result, Some(SignatureType::TypeVariable(b"E".to_vec())));
    let set = method_signature(&list, b"set", b"(ILjava/lang/Object;)Ljava/lang/Object;");
    assert_eq!(
        set.parameters,
        vec![
            SignatureType::Base(b'I'),
            SignatureType::TypeVariable(b"E".to_vec())
        ]
    );
    assert_eq!(set.result, Some(SignatureType::TypeVariable(b"E".to_vec())));
}

#[test]
fn arity_wildcard_missing_budget_and_cancellation_never_produce_found() {
    let mut custom = Headers::custom();
    for malformed in [
        class_type(b"LParent<Ljava/lang/String;Ljava/lang/Integer;>;"),
        class_type(b"LParent<*>;"),
    ] {
        let mut types = DeclaredGenericTypes::default();
        let result = bind_declared_type(
            &mut types,
            &SignatureType::Class(malformed),
            &LoaderId(APP.to_owned()),
            &[],
            &mut custom,
            &mut Budget::new(limits()),
        )
        .expect("unsupported declared source type is a normal dependency result");
        assert!(matches!(result, DependencyResult::Unknown));
    }

    let mut types = DeclaredGenericTypes::default();
    let mut budget = Budget::new(limits());
    let source = bound_class(&mut types, b"LCustomChild;", APP, &mut custom, &mut budget);
    let parent = header(PARENT, APP);
    let target = class_target(&parent, b"Parent");

    let mut missing = Headers::custom();
    missing.selected.remove(&(APP.to_owned(), b"Mid".to_vec()));
    assert!(matches!(
        declared_supertype(
            &mut types,
            source,
            &target,
            &mut missing,
            &mut Budget::new(limits())
        )
        .unwrap(),
        DependencyResult::Unknown,
    ));

    let mut no_steps = limits();
    no_steps.analysis_steps = 0;
    assert!(
        declared_supertype(
            &mut types,
            source,
            &target,
            &mut Headers::custom(),
            &mut Budget::new(no_steps),
        )
        .is_err()
    );

    let token = CancellationToken::new();
    token.cancel();
    let mut cancelled = Budget::with_cancellation_token(limits(), token);
    assert!(
        declared_supertype(
            &mut types,
            source,
            &target,
            &mut Headers::custom(),
            &mut cancelled,
        )
        .is_err()
    );
}

#[test]
fn resolved_custom_and_platform_members_instantiate_class_binders_only() {
    let mut custom = Headers::custom();
    let mut budget = Budget::new(limits());
    let mut types = DeclaredGenericTypes::default();
    let source = bound_class(&mut types, b"LCustomChild;", APP, &mut custom, &mut budget);
    let parent = header(PARENT, APP);
    let parent_field = resolved_member(&parent, b"Parent", b"field", b"Ljava/lang/Object;", false);
    let field_ty = declared_member_types(
        &mut types,
        source,
        &parent_field,
        17,
        &mut custom,
        &mut budget,
    )
    .expect("resolved physical field is instantiated");
    let DependencyResult::Found(DeclaredGenericMemberTypes::Field {
        bci,
        declaration,
        application,
        ty,
        erased_ty,
        ..
    }) = field_ty
    else {
        panic!("Parent.field instantiates under the Child-selected application");
    };
    assert_eq!(bci, 17);
    assert_eq!(declaration, parent_field);
    let DeclaredGenericType::Reference {
        declaration: applied_parent,
        arguments: applied_arguments,
    } = &types.types[application]
    else {
        panic!("the field application is the resolved Parent class type")
    };
    assert_eq!(applied_parent.definition, parent.definition);
    assert_eq!(applied_arguments.as_slice(), &[ty]);
    let list_arguments = assert_reference(&types, ty, custom.get(APP, b"java/util/List"));
    let [string_node] = list_arguments.as_slice() else {
        panic!("T instantiates to the Child-selected List<String>")
    };
    assert_reference(&types, *string_node, custom.get(APP, b"java/lang/String"));
    assert_reference(&types, erased_ty, custom.get(APP, b"java/lang/Object"));
    assert!(
        matches!(&parent_field.member, SymbolRef::Field { descriptor, .. } if descriptor.0 == b"Ljava/lang/Object;")
    );

    let parent_get = resolved_member(&parent, b"Parent", b"get", b"()Ljava/lang/Object;", true);
    let get = declared_member_types(
        &mut types,
        source,
        &parent_get,
        29,
        &mut custom,
        &mut budget,
    )
    .expect("resolved physical getter is instantiated");
    let DependencyResult::Found(DeclaredGenericMemberTypes::Method {
        declaration,
        parameters,
        result,
        ..
    }) = get
    else {
        panic!("Parent.get returns List<String>")
    };
    assert_eq!(declaration, parent_get);
    assert!(parameters.is_empty());
    assert_eq!(result, Some(ty), "T is the same bound List<String> node");
    assert!(
        matches!(&parent_get.member, SymbolRef::Method { descriptor, .. } if descriptor.0 == b"()Ljava/lang/Object;")
    );

    let parent_set = resolved_member(&parent, b"Parent", b"set", b"(Ljava/lang/Object;)V", true);
    let set = declared_member_types(
        &mut types,
        source,
        &parent_set,
        41,
        &mut custom,
        &mut budget,
    )
    .expect("resolved physical setter is instantiated");
    let DependencyResult::Found(DeclaredGenericMemberTypes::Method {
        parameters, result, ..
    }) = set
    else {
        panic!("Parent.set consumes List<String>")
    };
    assert_eq!(parameters, vec![ty]);
    assert_eq!(result, None);
    assert!(
        matches!(&parent_set.member, SymbolRef::Method { descriptor, .. } if descriptor.0 == b"(Ljava/lang/Object;)V")
    );

    let list_header = header(LIST, BOOT);
    let list_get = resolved_member(
        &list_header,
        b"java/util/List",
        b"get",
        b"(I)Ljava/lang/Object;",
        true,
    );
    let mut platform = Headers::platform();
    let mut platform_budget = Budget::new(limits());
    let mut types = DeclaredGenericTypes::default();
    let array_list = bound_class(
        &mut types,
        b"Ljava/util/ArrayList<Ljava/lang/String;>;",
        APP,
        &mut platform,
        &mut platform_budget,
    );
    let get = declared_member_types(
        &mut types,
        array_list,
        &list_get,
        29,
        &mut platform,
        &mut platform_budget,
    )
    .expect("resolved List.get is instantiated");
    let DependencyResult::Found(DeclaredGenericMemberTypes::Method {
        declaration,
        application,
        parameters,
        result: Some(result),
        erased_result: Some(erased_result),
        ..
    }) = get
    else {
        panic!("List.get returns String in ArrayList<String> context")
    };
    assert_eq!(declaration, list_get);
    let application_arguments =
        assert_reference(&types, application, platform.get(BOOT, b"java/util/List"));
    assert_eq!(
        application_arguments,
        vec![result],
        "the declaring application's E is the source's String node"
    );
    assert!(matches!(
        &types.types[parameters[0]],
        DeclaredGenericType::Base(b'I')
    ));
    assert_reference(&types, result, platform.get(BOOT, b"java/lang/String"));
    assert_reference(
        &types,
        erased_result,
        platform.get(BOOT, b"java/lang/Object"),
    );
    assert!(
        matches!(&list_get.member, SymbolRef::Method { descriptor, .. } if descriptor.0 == b"(I)Ljava/lang/Object;")
    );

    let list_set = resolved_member(
        &list_header,
        b"java/util/List",
        b"set",
        b"(ILjava/lang/Object;)Ljava/lang/Object;",
        true,
    );
    let set = declared_member_types(
        &mut types,
        array_list,
        &list_set,
        41,
        &mut platform,
        &mut platform_budget,
    )
    .expect("resolved List.set is instantiated");
    let DependencyResult::Found(DeclaredGenericMemberTypes::Method {
        parameters,
        result: Some(result),
        ..
    }) = set
    else {
        panic!("List.set consumes and returns String in this context")
    };
    assert!(matches!(
        &types.types[parameters[0]],
        DeclaredGenericType::Base(b'I')
    ));
    assert_eq!(parameters[1], result, "both E slots share the String node");
    assert_reference(&types, result, platform.get(BOOT, b"java/lang/String"));
    assert!(
        matches!(&list_set.member, SymbolRef::Method { descriptor, .. } if descriptor.0 == b"(ILjava/lang/Object;)Ljava/lang/Object;")
    );
}

#[test]
fn member_identity_loader_method_binder_and_injected_cycle_fail_closed() {
    let mut custom = Headers::custom();
    let mut budget = Budget::new(limits());
    let mut types = DeclaredGenericTypes::default();
    let source = bound_class(&mut types, b"LCustomChild;", APP, &mut custom, &mut budget);
    let parent = header(PARENT, APP);
    let field = resolved_member(&parent, b"Parent", b"field", b"Ljava/lang/Object;", false);

    let mut wrong_definition = field.clone();
    wrong_definition.definition = header(CHILD, APP).definition;
    let result = declared_member_types(
        &mut types,
        source,
        &wrong_definition,
        17,
        &mut custom,
        &mut Budget::new(limits()),
    )
    .unwrap();
    assert!(
        matches!(result, DependencyResult::Unknown),
        "a member identity that does not declare the symbol never instantiates"
    );

    let mut wrong_loader = field;
    wrong_loader.loader = LoaderId("other-loader".to_owned());
    let result = declared_member_types(
        &mut types,
        source,
        &wrong_loader,
        17,
        &mut custom,
        &mut Budget::new(limits()),
    )
    .unwrap();
    assert!(
        matches!(result, DependencyResult::Missing),
        "no selected application can reach a member identity outside the hierarchy"
    );

    let list = header(LIST, BOOT);
    let method_generic = resolved_member(
        &list,
        b"java/util/List",
        b"toArray",
        b"([Ljava/lang/Object;)[Ljava/lang/Object;",
        true,
    );
    let mut platform = Headers::platform();
    let mut platform_budget = Budget::new(limits());
    let mut types = DeclaredGenericTypes::default();
    let array_list = bound_class(
        &mut types,
        b"Ljava/util/ArrayList<Ljava/lang/String;>;",
        APP,
        &mut platform,
        &mut platform_budget,
    );
    let result = declared_member_types(
        &mut types,
        array_list,
        &method_generic,
        41,
        &mut platform,
        &mut platform_budget,
    )
    .unwrap();
    assert!(
        matches!(result, DependencyResult::Unknown),
        "method-level <T> binder is not captured from class E"
    );

    // Caller-supplied graph variant: actual classfile identity is retained, while Mid's parsed edge
    // is deliberately replaced with a cycle. This checks cycle classification only, not physical evidence.
    let mut cyclic = Headers::custom();
    let mid_key = (APP.to_owned(), b"Mid".to_vec());
    let mid = cyclic.selected.get_mut(&mid_key).unwrap();
    let signatures = std::sync::Arc::make_mut(mid.generic_signatures.as_mut().unwrap());
    let class = signatures.class.as_mut().unwrap();
    class.0.superclass = ClassType {
        segments: vec![ClassTypeSegment {
            binary_name: b"CustomChild".to_vec(),
            arguments: vec![class_type_argument(class_type(b"Ljava/lang/String;"))],
        }],
    };
    let result = declared_supertype(
        &mut types,
        source,
        &class_target(&parent, b"Parent"),
        &mut cyclic,
        &mut budget,
    )
    .unwrap();
    assert!(
        matches!(result, DependencyResult::Unknown),
        "injected ancestor cycle is Unknown, not Missing"
    );
}
