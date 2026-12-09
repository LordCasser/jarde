//! Class-level proofs for a Java 17 record whose source javac regenerates from its components
//! (JV-C 2.1/2.2): the per-component field/accessor pair, and the canonical constructor.
//!
//! For the constructor the caller has already established that the physical class is a legal
//! record, that the components and the header describe the same class, and that `constructor` is
//! the one selected public `<init>` with `code` read from the same bytes under the same budget.
//! The proof covers only the body: the whole `Code` is a call to the real `java/lang/Record.<init>()V`
//! followed, in
//! declaration order, by one `this.<component> = <parameter slot>` write per component, then
//! `return`. Anything else — a compact-constructor side effect, extra bytecode, control flow, a
//! handler, a misaligned slot or a reference to another member — is an ordinary refusal (`false`).
//! A body the reader could not read to its end for budget or cancellation is a stop.

use std::sync::Arc;

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    AttributeShell, BootstrapMethodFacts, ClassFacts, CpEntryFacts, CpEntryKind, DescriptorKind,
    InstructionOperands, MemberHeader, MethodCodeFacts, OutputLevel, attribute_facts,
    bootstrap_methods, cp_class_name, cp_entry, descriptor_facts,
};
use jarde_reader::model::{ExecutionReport, JvmBytes};
use jarde_reader::modern::{RecordComponentFacts, modern_facts};
use jarde_reader::prepared::PreparedClass;

use crate::ast::Type;
use crate::facts::ACC_PUBLIC;
use crate::names::{SourceClassNames, class_simple_name, source_class_name, source_identifier};
use crate::stop::{StopReason, charge, stop_from_error};

// JVMS 6.5 opcodes: the generic form and the four `_n` forms of each load family.
const OP_ILOAD: [u8; 5] = [0x15, 0x1a, 0x1b, 0x1c, 0x1d];
const OP_LLOAD: [u8; 5] = [0x16, 0x1e, 0x1f, 0x20, 0x21];
const OP_FLOAD: [u8; 5] = [0x17, 0x22, 0x23, 0x24, 0x25];
const OP_DLOAD: [u8; 5] = [0x18, 0x26, 0x27, 0x28, 0x29];
const OP_ALOAD: [u8; 5] = [0x19, 0x2a, 0x2b, 0x2c, 0x2d];
const OP_PUTFIELD: u8 = 0xb5;
const OP_INVOKESPECIAL: u8 = 0xb7;
const OP_RETURN: u8 = 0xb1;

/// The load family that reads a component's parameter and the number of local slots it occupies.
fn component_load(descriptor: &[u8]) -> Option<(&'static [u8], u16)> {
    match descriptor {
        b"Z" | b"B" | b"C" | b"S" | b"I" => Some((&OP_ILOAD, 1)),
        b"J" => Some((&OP_LLOAD, 2)),
        b"F" => Some((&OP_FLOAD, 1)),
        b"D" => Some((&OP_DLOAD, 2)),
        _ => component_type(descriptor).map(|_| (&OP_ALOAD[..], 1)),
    }
}

/// The local slot an instruction of `family` reads. The reader names the slot in `local` for the
/// generic and the `_n` forms alike, so the proof consumes that fact instead of re-deriving it.
fn loaded_local(operands: &InstructionOperands, family: &[u8]) -> Option<u16> {
    if !family.contains(&operands.effective_opcode) {
        return None;
    }
    Some(operands.local?.index)
}

/// `(owner, name, descriptor)` of the `Methodref` an instruction names, through the real constant
/// pool. Any other entry kind, or an index the pool does not hold, resolves to nothing.
fn method_ref<'a>(
    pool: &'a [CpEntryFacts],
    operands: &InstructionOperands,
) -> Option<(&'a JvmBytes, &'a JvmBytes, &'a JvmBytes)> {
    match &cp_entry(pool, operands.constant_pool_index?).ok()?.kind {
        CpEntryKind::MethodRef {
            owner,
            name,
            descriptor,
            ..
        } => Some((owner, name, descriptor)),
        _ => None,
    }
}

/// `(owner, name, descriptor)` of the `Fieldref` an instruction names; see [`method_ref`].
fn field_ref<'a>(
    pool: &'a [CpEntryFacts],
    operands: &InstructionOperands,
) -> Option<(&'a JvmBytes, &'a JvmBytes, &'a JvmBytes)> {
    match &cp_entry(pool, operands.constant_pool_index?).ok()?.kind {
        CpEntryKind::FieldRef {
            owner,
            name,
            descriptor,
            ..
        } => Some((owner, name, descriptor)),
        _ => None,
    }
}

/// Proves that the selected canonical constructor is the one javac regenerates from `components`.
///
/// Returns `true` only when the complete, handler-free `Code` is exactly
/// `aload_0; invokespecial java/lang/Record.<init>()V;`, then for each component in declaration
/// order `aload_0; <i|l>load <parameter slot>; putfield this.<component>`, the parameter slots
/// starting at 1 and advancing by each component's width, then `return`, and the header is an
/// `<init>` whose access flags equal `expected_access_flags` (`ACC_PUBLIC` for a public record or
/// `0` for a package-private record, with no `ACC_VARARGS`/`ACC_SYNTHETIC`/other bits), carries no
/// `Exceptions` attribute, and whose descriptor is the components' descriptors followed by `)V`.
/// Every reference is resolved through `pool`: the super call must be a `Methodref` to
/// `java/lang/Record.<init>()V`, and each write a `Fieldref` owned by `owner` carrying the
/// component's own name and descriptor.
///
/// `Ok(false)` is an ordinary refusal. `Err` is only the budget or cancellation stop that ended
/// the body read, or a poll of `budget` during the proof.
pub fn prove_canonical_constructor(
    owner: &JvmBytes,
    expected_access_flags: u16,
    components: &[RecordComponentFacts],
    constructor: &MemberHeader,
    code: &MethodCodeFacts,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    if !matches!(
        expected_access_flags,
        ACC_PUBLIC | ACC_PROTECTED | 0 | ACC_PRIVATE
    ) {
        return Ok(false);
    }
    if !matches!(code.execution, ExecutionReport::Complete { .. }) {
        return match code.stop_error() {
            Some(error) => Err(stop_from_error(budget, error.clone(), None)),
            // Not complete for a structural reason the reader reports elsewhere: nothing to prove.
            None => Ok(false),
        };
    }
    if !code.exception_handlers.is_empty() || code.exception_handler_count != 0 {
        return Ok(false);
    }
    // One analysis item per decoded instruction: the proof scans the body once.
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        code.instructions.len() as u64,
        None,
    )?;

    let mut descriptor = Vec::from(&b"("[..]);
    descriptor.extend(
        components
            .iter()
            .flat_map(|component| component.descriptor.0.iter().copied()),
    );
    descriptor.extend_from_slice(b")V");
    if constructor.access_flags != expected_access_flags
        || constructor.name.raw().0 != b"<init>"
        || constructor.descriptor.raw().0 != descriptor
        || constructor
            .attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"Exceptions")
    {
        return Ok(false);
    }

    let operands = code.operands();
    let mut position = 0usize;
    // The next instruction when it is one of `family`, else the proof is over.
    let mut next = |family: &[u8]| -> Option<&InstructionOperands> {
        let current = operands.get(position)?;
        position += 1;
        (family.contains(&current.effective_opcode)).then_some(current)
    };

    // `this`, then the real no-argument `java/lang/Record` constructor.
    let Some(this) = next(&OP_ALOAD) else {
        return Ok(false);
    };
    if loaded_local(this, &OP_ALOAD) != Some(0) {
        return Ok(false);
    }
    let Some(super_call) = next(&[OP_INVOKESPECIAL]) else {
        return Ok(false);
    };
    if !matches!(
        method_ref(pool, super_call),
        Some((class, name, descriptor))
            if class.0 == b"java/lang/Record" && name.0 == b"<init>" && descriptor.0 == b"()V"
    ) {
        return Ok(false);
    }

    let mut slot = 1u16;
    for component in components {
        budget
            .poll()
            .map_err(|error| stop_from_error(budget, error, None))?;
        let Some((load, width)) = component_load(&component.descriptor.0) else {
            return Ok(false);
        };
        let Some(this) = next(&OP_ALOAD) else {
            return Ok(false);
        };
        if loaded_local(this, &OP_ALOAD) != Some(0) {
            return Ok(false);
        }
        let Some(argument) = next(load) else {
            return Ok(false);
        };
        if loaded_local(argument, load) != Some(slot) {
            return Ok(false);
        }
        let Some(write) = next(&[OP_PUTFIELD]) else {
            return Ok(false);
        };
        if !matches!(
            field_ref(pool, write),
            Some((class, name, descriptor))
                if class == owner
                    && name.0 == component.name.0
                    && descriptor.0 == component.descriptor.0
        ) {
            return Ok(false);
        }
        slot += width;
    }

    if next(&[OP_RETURN]).is_none() {
        return Ok(false);
    }
    // Dead or extra bytecode after the `return` is not a body javac generates either.
    Ok(position == code.instructions.len())
}

/// Where a record component's `private final` field and its accessor sit in the physical member
/// tables: zero-based positions in `ClassFacts::fields` and `ClassFacts::methods`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordComponentMemberSlots {
    pub field_index: u64,
    pub accessor_index: u64,
}

// `private final` is the only flag set javac gives a record's component field, and `public` the
// only one it gives the accessor; any other bit is a member this proof does not know.
const ACC_PRIVATE_FINAL: u16 = 0x0002 | 0x0010;
const OP_GETFIELD: u8 = 0xb4;
const OP_IRETURN: u8 = 0xac;
const OP_LRETURN: u8 = 0xad;
const OP_FRETURN: u8 = 0xae;
const OP_DRETURN: u8 = 0xaf;

/// The `return` that carries a component's value back for any valid JVM field descriptor.
fn component_return(descriptor: &[u8]) -> Option<u8> {
    match descriptor {
        b"Z" | b"B" | b"C" | b"S" | b"I" => Some(OP_IRETURN),
        b"J" => Some(OP_LRETURN),
        b"F" => Some(OP_FRETURN),
        b"D" => Some(OP_DRETURN),
        _ => component_type(descriptor).map(|_| OP_ARETURN),
    }
}

/// The one physical position of the member with exactly these `name` and `descriptor` that also
/// carries `flags`. Two members of one signature are ambiguous whatever their flags, so the
/// signature is matched first and a non-unique signature resolves to nothing.
fn unique_member(
    members: &[MemberHeader],
    name: &[u8],
    descriptor: &[u8],
    flags: u16,
) -> Option<u64> {
    let mut found = members.iter().enumerate().filter(|(_, member)| {
        member.name.raw().0 == name && member.descriptor.raw().0 == descriptor
    });
    let (position, member) = found.next()?;
    (found.next().is_none() && member.access_flags == flags).then_some(position as u64)
}

/// Proves that each record component, in `Record` declaration order, owns one `private final`
/// field and one public no-argument accessor in the same physical class, and returns their
/// positions in `class.fields` / `class.methods`.
///
/// For component `T name` the field is exactly `private final T name` and the accessor exactly
/// `public T name()`. `bodies[accessor_index]` must be that accessor's complete, handler-free
/// `Code`, and it must be exactly `aload_0; getfield <Fieldref owner.name:T>; <i|l>return` — the
/// `this` the typed `local` names is slot 0, the field reference resolves to `owner` with the
/// component's own name and descriptor, and nothing follows the return.
///
/// `Ok(None)` is an ordinary refusal for any mismatch, duplicate, unsupported component type or
/// missing body; no partial mapping is ever returned. `Err` is only a budget or cancellation stop
/// (the body read's own, a poll, or the `IrItems` charge for the instructions scanned).
///
/// The caller guarantees the class is a legal record of these components (version, `Record`
/// attribute, owner binding) and decides what any further declared member means; this proof
/// covers only the per-component pair.
pub fn prove_record_component_members(
    owner: &JvmBytes,
    components: &[RecordComponentFacts],
    class: &ClassFacts,
    bodies: &[Option<&MethodCodeFacts>],
    budget: &mut Budget,
) -> Result<Option<Vec<RecordComponentMemberSlots>>, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    let mut slots = Vec::with_capacity(components.len());
    let mut names: Vec<&[u8]> = Vec::with_capacity(components.len());
    for component in components {
        budget
            .poll()
            .map_err(|error| stop_from_error(budget, error, None))?;
        // Two components of one name would both resolve to the same physical pair: a duplicate
        // declaration, not a one-to-one mapping.
        if names.contains(&component.name.0.as_slice()) {
            return Ok(None);
        }
        names.push(&component.name.0);
        let descriptor = component.descriptor.0.as_slice();
        let Some(return_opcode) = component_return(descriptor) else {
            return Ok(None);
        };
        let Some(field_index) = unique_member(
            &class.fields,
            &component.name.0,
            descriptor,
            ACC_PRIVATE_FINAL,
        ) else {
            return Ok(None);
        };
        let accessor_descriptor = [b"()", descriptor].concat();
        let Some(accessor_index) = unique_member(
            &class.methods,
            &component.name.0,
            &accessor_descriptor,
            ACC_PUBLIC,
        ) else {
            return Ok(None);
        };
        let Some(Some(code)) = bodies.get(accessor_index as usize) else {
            return Ok(None);
        };
        if !matches!(code.execution, ExecutionReport::Complete { .. }) {
            return match code.stop_error() {
                Some(error) => Err(stop_from_error(budget, error.clone(), None)),
                None => Ok(None),
            };
        }
        if !code.exception_handlers.is_empty() || code.exception_handler_count != 0 {
            return Ok(None);
        }
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            code.instructions.len() as u64,
            None,
        )?;

        let operands = code.operands();
        let [this, read, tail] = operands else {
            return Ok(None);
        };
        if loaded_local(this, &OP_ALOAD) != Some(0)
            || read.effective_opcode != OP_GETFIELD
            || !matches!(
                field_ref(&class.constant_pool, read),
                Some((class_owner, name, field)) if class_owner == owner
                    && name.0 == component.name.0
                    && field.0 == descriptor
            )
            || tail.effective_opcode != return_opcode
        {
            return Ok(None);
        }
        slots.push(RecordComponentMemberSlots {
            field_index,
            accessor_index,
        });
    }
    Ok(Some(slots))
}

/// Where the three `ObjectMethods`-backed methods sit in the physical method table: zero-based
/// positions in `ClassFacts::methods`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordObjectMethodSlots {
    pub equals_index: u64,
    pub hash_code_index: u64,
    pub to_string_index: u64,
}

// javac marks the three generated methods `public final`.
const ACC_PUBLIC_FINAL: u16 = ACC_PUBLIC | 0x0010;
const OP_INVOKEDYNAMIC: u8 = 0xba;
const OP_ARETURN: u8 = 0xb0;
// JVMS 5.4.3.5 reference kinds.
const REF_GET_FIELD: u8 = 1;
const REF_INVOKE_STATIC: u8 = 6;
const OBJECT_METHODS_BOOTSTRAP: (&[u8], &[u8]) = (
    b"java/lang/runtime/ObjectMethods",
    b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/TypeDescriptor;Ljava/lang/Class;Ljava/lang/String;[Ljava/lang/invoke/MethodHandle;)Ljava/lang/Object;",
);

/// One generated method: its name, its ordinary method descriptor (no receiver), the indy
/// call-site descriptor (the receiver `Lowner;` comes first, the result is returned unchanged),
/// how many locals the body loads before the indy (`this`, plus `equals`' argument) and the
/// opcode that returns it.
struct ObjectMethodShape {
    name: &'static [u8],
    method_descriptor: &'static [u8],
    indy_descriptor: Vec<u8>,
    locals: usize,
    return_opcode: u8,
}

fn object_method_shapes(owner: &[u8]) -> [ObjectMethodShape; 3] {
    let receiver = [b"L", owner, b";"].concat();
    [
        ObjectMethodShape {
            name: b"equals",
            method_descriptor: b"(Ljava/lang/Object;)Z",
            indy_descriptor: [b"(", receiver.as_slice(), b"Ljava/lang/Object;)Z"].concat(),
            locals: 2,
            return_opcode: OP_IRETURN,
        },
        ObjectMethodShape {
            name: b"hashCode",
            method_descriptor: b"()I",
            indy_descriptor: [b"(", receiver.as_slice(), b")I"].concat(),
            locals: 1,
            return_opcode: OP_IRETURN,
        },
        ObjectMethodShape {
            name: b"toString",
            method_descriptor: b"()Ljava/lang/String;",
            indy_descriptor: [b"(", receiver.as_slice(), b")Ljava/lang/String;"].concat(),
            locals: 1,
            return_opcode: OP_ARETURN,
        },
    ]
}

/// The `(owner, name, descriptor)` the `MethodHandle` at `handle_index` refers to, when its
/// reference kind is `kind` and that kind's constant kind matches: `REF_invokeStatic` resolves a
/// `Methodref`, `REF_getField` a `Fieldref`. Any other pairing resolves to nothing.
fn handle_ref(
    pool: &[CpEntryFacts],
    kind: u8,
    handle_index: u16,
) -> Option<(&JvmBytes, &JvmBytes, &JvmBytes)> {
    let CpEntryKind::MethodHandle {
        reference_kind,
        reference_index,
    } = &cp_entry(pool, handle_index).ok()?.kind
    else {
        return None;
    };
    let entry = &cp_entry(pool, *reference_index).ok()?.kind;
    match (reference_kind, entry) {
        (
            &REF_INVOKE_STATIC,
            CpEntryKind::MethodRef {
                owner,
                name,
                descriptor,
                ..
            },
        )
        | (
            &REF_GET_FIELD,
            CpEntryKind::FieldRef {
                owner,
                name,
                descriptor,
                ..
            },
        ) if *reference_kind == kind => Some((owner, name, descriptor)),
        _ => None,
    }
}

/// Whether the bootstrap row an `invokedynamic` names is the `ObjectMethods.bootstrap` row for
/// these components: a `REF_invokeStatic` handle to that method, then static arguments in order
/// `CONSTANT_Class owner`, `CONSTANT_String "<names joined by ;>"`, and one `REF_getField` handle
/// per component to the `Fieldref` of `owner` carrying the component's name and descriptor.
fn bootstrap_row_matches(
    owner: &JvmBytes,
    components: &[RecordComponentFacts],
    names: &[u8],
    pool: &[CpEntryFacts],
    row: &BootstrapMethodFacts,
) -> bool {
    let Some((class, name, descriptor)) = handle_ref(pool, REF_INVOKE_STATIC, row.method_ref)
    else {
        return false;
    };
    if class.0 != OBJECT_METHODS_BOOTSTRAP.0
        || name.0 != b"bootstrap"
        || descriptor.0 != OBJECT_METHODS_BOOTSTRAP.1
        || row.arguments.len() != components.len() + 2
    {
        return false;
    }
    let class_argument = matches!(
        cp_entry(pool, row.arguments[0]).ok().map(|entry| &entry.kind),
        Some(CpEntryKind::Class { name, .. }) if name == owner
    );
    let names_argument = matches!(
        cp_entry(pool, row.arguments[1]).ok().map(|entry| &entry.kind),
        Some(CpEntryKind::String { value, .. }) if value.0 == names
    );
    class_argument
        && names_argument
        && components
            .iter()
            .zip(&row.arguments[2..])
            .all(|(component, argument)| {
                matches!(
                    handle_ref(pool, REF_GET_FIELD, *argument),
                    Some((field_owner, field_name, field_descriptor))
                        if field_owner == owner
                            && field_name.0 == component.name.0
                            && field_descriptor.0 == component.descriptor.0
                )
            })
}

/// Whether one `invokedynamic` operand is the call site of `shape` bound to a matching row.
fn indy_is_object_method(
    owner: &JvmBytes,
    components: &[RecordComponentFacts],
    names: &[u8],
    class: &ClassFacts,
    bootstraps: &[BootstrapMethodFacts],
    shape: &ObjectMethodShape,
    indy: &InstructionOperands,
) -> bool {
    let pool = &class.constant_pool;
    let Some(CpEntryKind::InvokeDynamic {
        bootstrap_method_attr_index,
        name,
        descriptor,
        ..
    }) = cp_entry(pool, indy.constant_pool_index.unwrap_or(0))
        .ok()
        .map(|entry| &entry.kind)
    else {
        return false;
    };
    name.0 == shape.name
        && descriptor.0 == shape.indy_descriptor
        && bootstraps
            .get(usize::from(*bootstrap_method_attr_index))
            .is_some_and(|row| bootstrap_row_matches(owner, components, names, pool, row))
}

/// Proves that `equals(Object)`, `hashCode()` and `toString()` are the `ObjectMethods.bootstrap`
/// methods javac derives from `components`, and returns their physical positions.
///
/// Each is the unique method of its exact name and descriptor with `public final` flags; its
/// complete, handler-free `Code` is exactly `aload_0` (and `aload_1` for `equals`), one
/// `invokedynamic` whose `InvokeDynamic` entry carries the method's own name and that descriptor
/// with `Lowner;` as receiver, and the matching return. The indy's bootstrap row must satisfy
/// [`bootstrap_row_matches`]. The three methods may share a row or not, and nothing depends on
/// their order in the method table.
///
/// `Ok(None)` is an ordinary refusal for any mismatch; no partial slots are returned. `Err` is
/// only a budget or cancellation stop. The caller guarantees the same-class binding of every
/// input and that `components` are the record's proved components.
pub fn prove_record_object_methods(
    owner: &JvmBytes,
    components: &[RecordComponentFacts],
    class: &ClassFacts,
    bodies: &[Option<&MethodCodeFacts>],
    bootstraps: &[BootstrapMethodFacts],
    budget: &mut Budget,
) -> Result<Option<RecordObjectMethodSlots>, StopReason> {
    let names = components
        .iter()
        .map(|component| component.name.0.as_slice())
        .collect::<Vec<_>>()
        .join(&b';');
    let mut proved = Vec::with_capacity(3);
    for shape in object_method_shapes(&owner.0) {
        budget
            .poll()
            .map_err(|error| stop_from_error(budget, error, None))?;
        let Some(index) = unique_member(
            &class.methods,
            shape.name,
            shape.method_descriptor,
            ACC_PUBLIC_FINAL,
        ) else {
            return Ok(None);
        };
        let Some(Some(code)) = bodies.get(index as usize) else {
            return Ok(None);
        };
        if !matches!(code.execution, ExecutionReport::Complete { .. }) {
            return match code.stop_error() {
                Some(error) => Err(stop_from_error(budget, error.clone(), None)),
                None => Ok(None),
            };
        }
        if !code.exception_handlers.is_empty() || code.exception_handler_count != 0 {
            return Ok(None);
        }
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            code.instructions.len() as u64,
            None,
        )?;
        let operands = code.operands();
        let (loads, tail) = operands
            .split_at_checked(shape.locals)
            .unwrap_or((&[], &[]));
        let [indy, ret] = tail else {
            return Ok(None);
        };
        if !loads
            .iter()
            .enumerate()
            .all(|(slot, load)| loaded_local(load, &OP_ALOAD) == Some(slot as u16))
            || indy.effective_opcode != OP_INVOKEDYNAMIC
            || ret.effective_opcode != shape.return_opcode
            || !indy_is_object_method(owner, components, &names, class, bootstraps, &shape, indy)
        {
            return Ok(None);
        }
        proved.push(index);
    }
    let [equals_index, hash_code_index, to_string_index] = proved.as_slice() else {
        return Ok(None);
    };
    Ok(Some(RecordObjectMethodSlots {
        equals_index: *equals_index,
        hash_code_index: *hash_code_index,
        to_string_index: *to_string_index,
    }))
}

// ---- JV-C 2.4: one physical class's whole record proof ---------------------------------

/// What one prepared physical class is, as a `record` source candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordProjectionDecision {
    /// The class carries no `Record` attribute: not this proof's subject.
    NotRecord,
    /// A `Record` attribute is present but the class is not a top-level record whose members javac
    /// regenerates from its components; the text names the first refusal.
    Refused(String),
    /// Every generated member is proved for this class; the indices are 0-based positions in the
    /// physical member tables of the class this proof read.
    Proved(Box<ProvedRecord>),
}

/// Nesting identity of a proved Java 17+ `record`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordNesting {
    /// Top-level `record` declaration (`public` or package-private).
    TopLevel,
    /// Direct static member `record` nested inside an enclosing class or interface.
    StaticMember {
        outer_class: JvmBytes,
        simple_name: String,
        nest_host: JvmBytes,
        member_access_flags: u16,
    },
}

/// Declared visibility of a custom canonical record constructor (JLS §8.10.4.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordConstructorVisibility {
    Public,
    Protected,
    PackagePrivate,
    Private,
}

/// How a proved record's canonical constructor should be emitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordCanonicalConstructor {
    /// Compiler-generated canonical constructor (`super(); this.c = c; ...; return;`): omitted.
    Generated(u64),
    /// Explicit or compact canonical constructor with custom logic: emitted in the record body
    /// without the implicit `super();` (JLS §8.10.4.1), with component parameter names and its
    /// exact declared visibility.
    Custom {
        index: u64,
        visibility: RecordConstructorVisibility,
    },
}

impl RecordCanonicalConstructor {
    pub const fn index(self) -> u64 {
        match self {
            Self::Generated(index) | Self::Custom { index, .. } => index,
        }
    }
}

/// One record whose declaration javac regenerates from its components and any kept members.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedRecord {
    /// Visibility flags of the record declaration (`ACC_PUBLIC`, `ACC_PROTECTED`,
    /// `ACC_PRIVATE`, or package-private `0`).
    pub access_flags: u16,
    /// The record's Java simple name (for nested records, the `InnerClasses` simple name).
    pub simple_name: String,
    /// Top-level or direct static member nesting identity.
    pub nesting: RecordNesting,
    /// Direct interfaces spelled in `implements ...`, in classfile declaration order.
    pub interfaces: Vec<String>,
    /// Components in `Record` declaration order.
    pub components: Vec<ProvedRecordComponent>,
    /// The canonical constructor's physical method index and whether it is generated or custom.
    pub canonical_constructor: RecordCanonicalConstructor,
    /// Positions in the physical field table, one per component in order (omitted in source).
    pub field_indices: Vec<u64>,
    /// Positions in the physical method table for generated accessors (omitted in source).
    pub accessor_indices: Vec<u64>,
    /// The three generated object methods' positions in the physical method table.
    pub object_methods: RecordObjectMethodSlots,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedRecordComponent {
    pub name: String,
    pub ty: Type,
}

// javac's flags for a record class and for the canonical constructor's parameters.
const ACC_PRIVATE: u16 = 0x0002;
const ACC_PROTECTED: u16 = 0x0004;
const ACC_STATIC: u16 = 0x0008;
const ACC_FINAL: u16 = 0x0010;
const ACC_SUPER: u16 = 0x0020;
const ACC_MANDATED: u16 = 0x8000;
const VISIBILITY_MASK: u16 = ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED;
const RECORD_SUPER: &[u8] = b"java/lang/Record";
const OBJECT_METHOD_NAMES: &[&[u8]] = &[
    b"clone",
    b"finalize",
    b"getClass",
    b"hashCode",
    b"notify",
    b"notifyAll",
    b"toString",
    b"wait",
];
// Class attributes a default record carries that state nothing about its declaration.
const NEUTRAL_CLASS_ATTRIBUTES: &[&[u8]] = &[b"SourceFile", b"InnerClasses", b"NestHost"];
// Member attributes a default record member carries; `MethodParameters` is judged for the
// constructor alone below.
const NEUTRAL_MEMBER_ATTRIBUTES: &[&[u8]] = &[b"Code", b"LineNumberTable", b"LocalVariableTable"];

fn component_type(descriptor: &[u8]) -> Option<Type> {
    let parsed = descriptor_facts(descriptor, DescriptorKind::Field).ok()?;
    let component = parsed.single()?;
    crate::type_of_component(component)
}

/// Proves that a non-generated canonical constructor begins with `aload_0; invokespecial
/// java/lang/Record.<init>()V`, matches the canonical descriptor, carries no `Exceptions`
/// attribute, and declares a legal JLS §8.10.4.1 visibility (no less accessible than the record
/// class, with no `ACC_VARARGS`/`ACC_SYNTHETIC`/other unproved bits).
fn prove_custom_canonical_constructor_prefix(
    expected_implicit_access: u16,
    components: &[RecordComponentFacts],
    constructor: &MemberHeader,
    code: &MethodCodeFacts,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<Option<RecordConstructorVisibility>, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    if !matches!(code.execution, ExecutionReport::Complete { .. }) {
        return match code.stop_error() {
            Some(error) => Err(stop_from_error(budget, error.clone(), None)),
            None => Ok(None),
        };
    }
    let visibility = match (expected_implicit_access, constructor.access_flags) {
        (ACC_PUBLIC | ACC_PROTECTED | 0 | ACC_PRIVATE, ACC_PUBLIC) => {
            RecordConstructorVisibility::Public
        }
        (ACC_PROTECTED | 0 | ACC_PRIVATE, ACC_PROTECTED) => RecordConstructorVisibility::Protected,
        (0 | ACC_PRIVATE, 0) => RecordConstructorVisibility::PackagePrivate,
        (ACC_PRIVATE, ACC_PRIVATE) => RecordConstructorVisibility::Private,
        _ => return Ok(None),
    };
    let mut descriptor = Vec::from(&b"("[..]);
    descriptor.extend(
        components
            .iter()
            .flat_map(|component| component.descriptor.0.iter().copied()),
    );
    descriptor.extend_from_slice(b")V");
    if constructor.name.raw().0 != b"<init>"
        || constructor.descriptor.raw().0 != descriptor
        || constructor
            .attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"Exceptions")
    {
        return Ok(None);
    }
    let operands = code.operands();
    if operands.len() < 2 {
        return Ok(None);
    }
    let prefix_ok = loaded_local(&operands[0], &OP_ALOAD) == Some(0)
        && operands[1].effective_opcode == OP_INVOKESPECIAL
        && matches!(
            method_ref(pool, &operands[1]),
            Some((class, name, desc))
                if class.0 == b"java/lang/Record" && name.0 == b"<init>" && desc.0 == b"()V"
        );
    Ok(prefix_ok.then_some(visibility))
}

fn refuse(reason: impl Into<String>) -> Result<RecordProjectionDecision, StopReason> {
    Ok(RecordProjectionDecision::Refused(reason.into()))
}

fn attribute_is_neutral(shell: &AttributeShell, neutral: &[&[u8]]) -> bool {
    neutral.contains(&shell.name.raw().0.as_slice())
}

fn internal_package(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&byte| byte == b'/') {
        Some(pos) => &name[..pos],
        None => b"",
    }
}

/// Proves the whole `record` declaration of one prepared physical class, or refuses it.
/// `NotRecord` is answered only when the class has no `Record` attribute. With one, the class must
/// be a 61.0 `public final` top-level class whose direct superclass is `java/lang/Record`, with no
/// interfaces, no class attribute beyond `Record`, `BootstrapMethods`, `SourceFile` and
/// `InnerClasses` rows that name other classes only, and exactly the members javac derives: as
/// many `private final` fields as components (no attributes), the accessors, the three object
/// methods and the canonical constructor — each proved by the three proofs above — and no other
/// member. For nonzero components, the constructor's `MethodParameters` must name them in order
/// with no flags. A zero-component constructor may omit the attribute; an empty compact
/// constructor may carry `mandated` flags on some compilers, and the proof follows the metadata
/// actually present. Members may carry only `Code`, `LineNumberTable` and `LocalVariableTable`
/// besides that.
///
/// Every member body comes from `shared_method_code` of the same prepared class; the `Record`
/// components are the reader's own `modern_facts`, and the bootstrap rows its `bootstrap_methods`.
/// Nothing is published: the result is the set of promises a later assembly redeems. The class's
/// simple name is spelled by `class_simple_name`; the Java 17 restricted-name gate stays with the
/// writer that holds the source target. `Err` is only a budget or cancellation stop.
pub fn prove_prepared_record(
    prepared: &PreparedClass,
    budget: &mut Budget,
) -> Result<RecordProjectionDecision, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    let facts = prepared.class_facts();
    let bytes = prepared.bytes();
    let pool = &facts.constant_pool;
    // The candidate is the class's own `Record` attribute shells, before any modern scan: a
    // class without one is not a record, and a class with more than one is refused as ambiguous.
    let record_shells = facts
        .attributes
        .iter()
        .filter(|shell| shell.name.raw().0 == b"Record")
        .count();
    match record_shells {
        0 => return Ok(RecordProjectionDecision::NotRecord),
        1 => {}
        _ => return refuse("the class declares more than one Record attribute"),
    }
    let modern = match modern_facts(bytes, facts, OutputLevel::Java8, budget) {
        Ok(modern) => modern,
        Err(error) => {
            return reader_stop(budget, error, || {
                refuse("the Record attribute does not read")
            });
        }
    };
    let Some(record) = &modern.record else {
        return refuse("the Record attribute is not legal for this class file");
    };
    let class_attributes = match attribute_facts(bytes, &facts.attributes, pool, budget) {
        Ok(attributes) => attributes,
        Err(error) => {
            return reader_stop(budget, error, || refuse("a class attribute does not read"));
        }
    };

    let this_class = facts.this_class.raw();
    let Some(top_level_simple_name) = class_simple_name(&this_class.0) else {
        return refuse("class name is not a spellable Java simple name");
    };
    if !crate::facts::is_standard_classfile_at_least(
        facts.major_version,
        facts.minor_version,
        crate::facts::JAVA_16_MAJOR,
    ) {
        return refuse("class file version is not a standard release >= 60.0");
    }
    if facts
        .super_class
        .as_ref()
        .map(|name| name.raw().0.as_slice())
        != Some(RECORD_SUPER)
    {
        return refuse("direct superclass is not java/lang/Record");
    }
    let mut interfaces = Vec::with_capacity(facts.interfaces.len());
    for interface in &facts.interfaces {
        let Some(name) = source_class_name(interface.raw()) else {
            return refuse("a record interface has no faithful source name");
        };
        interfaces.push(name);
    }
    if class_attributes.enclosing_method.is_some()
        || facts
            .attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"EnclosingMethod")
    {
        return refuse("local or anonymous record (EnclosingMethod) is not supported");
    }
    let has_nest_host = facts
        .attributes
        .iter()
        .any(|shell| shell.name.raw().0 == b"NestHost");
    let has_nest_members = facts
        .attributes
        .iter()
        .any(|shell| shell.name.raw().0 == b"NestMembers");
    if has_nest_host && has_nest_members {
        return refuse("record class declares both NestHost and NestMembers");
    }
    if facts.attributes.iter().any(|shell| {
        !attribute_is_neutral(shell, NEUTRAL_CLASS_ATTRIBUTES)
            && shell.name.raw().0 != b"Record"
            && shell.name.raw().0 != b"BootstrapMethods"
    }) {
        return refuse("class declares an attribute this slice cannot reproduce");
    }
    let mut self_rows = Vec::new();
    for row in &class_attributes.inner_classes {
        let Ok(name) = cp_class_name(pool, row.class_index) else {
            return refuse("an InnerClasses row has an invalid class index");
        };
        if name.0 == this_class.0 {
            self_rows.push(row);
        }
    }
    let (record_access_flags, simple_name, nesting) = match self_rows.as_slice() {
        [] => {
            if has_nest_host || class_attributes.nest_host.is_some() {
                return refuse("top-level record must not declare NestHost");
            }
            if facts.access_flags != ACC_PUBLIC | ACC_FINAL | ACC_SUPER
                && facts.access_flags != ACC_FINAL | ACC_SUPER
            {
                return refuse("record class is not a top-level final record");
            }
            (
                facts.access_flags & ACC_PUBLIC,
                top_level_simple_name,
                RecordNesting::TopLevel,
            )
        }
        [self_row] => {
            if self_row.outer_class_index == 0 {
                return refuse("local or anonymous record has no enclosing class in InnerClasses");
            }
            let Ok(outer_class) = cp_class_name(pool, self_row.outer_class_index) else {
                return refuse("nested record InnerClasses self row has invalid outer_class_index");
            };
            if source_class_name(&outer_class).is_none() {
                return refuse("nested record enclosing class name is not spellable");
            }
            let Some(inner_name_bytes) = self_row.inner_name.as_ref() else {
                return refuse("nested record InnerClasses self row has no inner_name");
            };
            let Some(inner_simple_name) = source_identifier(&inner_name_bytes.0) else {
                return refuse("nested record inner_name is not a Java identifier");
            };
            if crate::declaration::undeclarable_type_identifier(
                crate::SourceTarget::JAVA_17,
                inner_simple_name.as_bytes(),
            )
            .is_some()
            {
                return refuse("nested record inner_name is a Java 17 restricted type identifier");
            }
            let mut expected_binary = outer_class.0.clone();
            expected_binary.push(b'$');
            expected_binary.extend_from_slice(&inner_name_bytes.0);
            if this_class.0 != expected_binary {
                return refuse("nested record binary name disagrees with InnerClasses outer$inner");
            }
            let member_access_flags = self_row.access_flags;
            let allowed_member_bits = ACC_STATIC | ACC_FINAL | VISIBILITY_MASK;
            if member_access_flags & (ACC_STATIC | ACC_FINAL) != (ACC_STATIC | ACC_FINAL)
                || member_access_flags & !allowed_member_bits != 0
                || (member_access_flags & VISIBILITY_MASK).count_ones() > 1
            {
                return refuse(
                    "nested record InnerClasses self row is not a static final member record",
                );
            }
            let member_vis = member_access_flags & VISIBILITY_MASK;
            let expected_class_flags = match member_vis {
                ACC_PUBLIC | ACC_PROTECTED => ACC_PUBLIC | ACC_FINAL | ACC_SUPER,
                0 | ACC_PRIVATE => ACC_FINAL | ACC_SUPER,
                _ => unreachable!("at most one visibility bit"),
            };
            if facts.access_flags != expected_class_flags {
                return refuse(
                    "nested record ClassFile access_flags disagree with InnerClasses visibility",
                );
            }
            let Some(nest_host) = class_attributes.nest_host.clone() else {
                return refuse("nested record is missing NestHost attribute");
            };
            if internal_package(&nest_host.0) != internal_package(&this_class.0) {
                return refuse("nested record NestHost is not in the same package");
            }
            if nest_host.0 != outer_class.0 {
                return refuse("nested record NestHost disagrees with its direct enclosing class");
            }
            (
                member_vis,
                inner_simple_name.clone(),
                RecordNesting::StaticMember {
                    outer_class,
                    simple_name: inner_simple_name,
                    nest_host,
                    member_access_flags,
                },
            )
        }
        _ => return refuse("record class has duplicate InnerClasses self rows"),
    };

    let components = record.components.clone();
    let mut proved_components = Vec::with_capacity(components.len());
    let mut names: Vec<&[u8]> = Vec::with_capacity(components.len());
    for component in &components {
        budget
            .poll()
            .map_err(|error| stop_from_error(budget, error, None))?;
        if !component.attributes.is_empty() {
            return refuse("a component declares an attribute");
        }
        let Some(ty) = component_type(&component.descriptor.0) else {
            return refuse("a component's type descriptor is not spellable");
        };
        let Some(name) = source_identifier(&component.name.0) else {
            return refuse("a component name is not a Java identifier");
        };
        if OBJECT_METHOD_NAMES.contains(&component.name.0.as_slice()) {
            return refuse("a component is named after an Object method");
        }
        if names.contains(&component.name.0.as_slice()) {
            return refuse("two components share one name");
        }
        names.push(&component.name.0);
        proved_components.push(ProvedRecordComponent { name, ty });
    }

    if facts.fields.len() < components.len() {
        return refuse("record class has fewer fields than components");
    }
    if facts.methods.iter().any(|method| {
        method.attributes.iter().any(|shell| {
            !attribute_is_neutral(shell, NEUTRAL_MEMBER_ATTRIBUTES)
                && !(shell.name.raw().0 == b"MethodParameters" && method.name.raw().0 == b"<init>")
                && shell.name.raw().0 != b"Exceptions"
        })
    }) {
        return refuse("a method declares an attribute this slice cannot reproduce");
    }

    // Every body this proof needs, decoded once through the prepared class's shared path.
    let slots = prepared.method_slots();
    let mut bodies: Vec<Option<Arc<MethodCodeFacts>>> = vec![None; facts.methods.len()];
    for (index, method) in facts.methods.iter().enumerate() {
        let generated = method.name.raw().0 == b"<init>"
            || components
                .iter()
                .any(|component| component.name.0 == method.name.raw().0)
            || matches!(
                method.name.raw().0.as_slice(),
                b"equals" | b"hashCode" | b"toString"
            );
        if generated {
            let Some(slot) = slots.get(index) else {
                return refuse("prepared method table does not reach a generated member");
            };
            bodies[index] = Some(match prepared.shared_method_code(slot.ordinal, budget) {
                Ok(code) => code,
                Err(error) => {
                    return reader_stop(budget, error, || {
                        refuse("a generated member has no decodable body")
                    });
                }
            });
        }
    }
    let table: Vec<Option<&MethodCodeFacts>> = bodies.iter().map(|body| body.as_deref()).collect();
    let owner = JvmBytes(this_class.0.clone());

    let Some(member_slots) =
        prove_record_component_members(&owner, &components, facts, &table, budget)?
    else {
        return refuse("a component's field or accessor is not the generated pair");
    };
    let Some(bootstrap_shell) = facts
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0 == b"BootstrapMethods")
    else {
        return refuse("the record's object methods need a BootstrapMethods attribute");
    };
    let bootstraps = match bootstrap_methods(bytes, bootstrap_shell, pool, budget) {
        Ok(rows) => rows,
        Err(error) => {
            return reader_stop(budget, error, || refuse("BootstrapMethods does not read"));
        }
    };
    let Some(object_slots) =
        prove_record_object_methods(&owner, &components, facts, &table, &bootstraps, budget)?
    else {
        return refuse("equals, hashCode or toString is not the generated ObjectMethods method");
    };
    let mut canonical_descriptor = Vec::from(&b"("[..]);
    canonical_descriptor.extend(
        components
            .iter()
            .flat_map(|component| component.descriptor.0.iter().copied()),
    );
    canonical_descriptor.extend_from_slice(b")V");
    let constructors = facts
        .methods
        .iter()
        .enumerate()
        .filter(|(_, method)| {
            method.name.raw().0 == b"<init>" && method.descriptor.raw().0 == canonical_descriptor
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let [constructor] = constructors.as_slice() else {
        return refuse("the class does not declare a unique canonical constructor");
    };
    let Some(constructor_code) = bodies[*constructor].as_deref() else {
        return refuse("the constructor has no decoded body");
    };
    let has_exceptions_attr = |method_index: usize| {
        facts.methods[method_index]
            .attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"Exceptions")
    };
    if has_exceptions_attr(*constructor) {
        return refuse("the canonical constructor declares an Exceptions attribute");
    }
    if member_slots
        .iter()
        .any(|slot| has_exceptions_attr(slot.accessor_index as usize))
        || has_exceptions_attr(object_slots.equals_index as usize)
        || has_exceptions_attr(object_slots.hash_code_index as usize)
        || has_exceptions_attr(object_slots.to_string_index as usize)
    {
        return refuse("an omitted generated record method declares an Exceptions attribute");
    }
    let expected_implicit_access = record_access_flags;
    let canonical_constructor = if prove_canonical_constructor(
        &owner,
        expected_implicit_access,
        &components,
        &facts.methods[*constructor],
        constructor_code,
        pool,
        budget,
    )? {
        RecordCanonicalConstructor::Generated(*constructor as u64)
    } else if let Some(visibility) = prove_custom_canonical_constructor_prefix(
        expected_implicit_access,
        &components,
        &facts.methods[*constructor],
        constructor_code,
        pool,
        budget,
    )? {
        RecordCanonicalConstructor::Custom {
            index: *constructor as u64,
            visibility,
        }
    } else {
        return refuse("the constructor is not the canonical one");
    };
    let constructor_attributes =
        match attribute_facts(bytes, &facts.methods[*constructor].attributes, pool, budget) {
            Ok(attributes) => attributes,
            Err(error) => {
                return reader_stop(budget, error, || {
                    refuse("a constructor attribute does not read")
                });
            }
        };
    let is_custom = matches!(
        canonical_constructor,
        RecordCanonicalConstructor::Custom { .. }
    );
    match &constructor_attributes.method_parameters {
        None if components.is_empty() || is_custom => {}
        Some(parameters)
            if parameters.len() == components.len()
                && parameters
                    .iter()
                    .zip(&components)
                    .all(|(parameter, component)| {
                        parameter
                            .name
                            .as_ref()
                            .map(|name| name.0 == component.name.0)
                            == Some(true)
                            && (parameter.access_flags == 0
                                || (is_custom && parameter.access_flags == ACC_MANDATED))
                    }) => {}
        _ => return refuse("the constructor's MethodParameters do not name the components"),
    }

    // Component fields must carry no attributes; any extra fields must be static (JLS §8.10.2).
    let component_field_indices: Vec<u64> =
        member_slots.iter().map(|slot| slot.field_index).collect();
    for (index, field) in facts.fields.iter().enumerate() {
        if component_field_indices.contains(&(index as u64)) {
            if !field.attributes.is_empty() {
                return refuse("a component field declares an attribute");
            }
        } else if field.access_flags & ACC_STATIC == 0 {
            return refuse("record class declares a non-static non-component field");
        }
    }

    Ok(RecordProjectionDecision::Proved(Box::new(ProvedRecord {
        access_flags: record_access_flags,
        simple_name,
        nesting,
        interfaces,
        components: proved_components,
        canonical_constructor,
        field_indices: component_field_indices,
        accessor_indices: member_slots
            .iter()
            .map(|slot| slot.accessor_index)
            .collect(),
        object_methods: object_slots,
    })))
}

/// Emits a proved custom/compact canonical record constructor from its same-run AST: drops the
/// leading implicit `super();` (JLS §8.10.4.1) and renames canonical formal parameters to the
/// exact `Record` component names after checking there are no local name collisions.
pub fn emit_custom_canonical_record_constructor(
    proved: &ProvedRecord,
    ast: &crate::report::ClassSourceMethodAst,
    source_names: SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<Option<String>, StopReason> {
    Ok(
        emit_custom_canonical_record_constructor_inner(proved, ast, source_names, false, budget)?
            .map(|ctor| ctor.text),
    )
}

/// Emits a custom or compact canonical constructor for a folded nested record together with exact
/// `SourceMap` segments for its statement body so `MemberFold` can prove and rewrite sibling type
/// references inside the constructor body.
pub fn emit_folded_custom_canonical_record_constructor(
    proved: &ProvedRecord,
    ast: &crate::report::ClassSourceMethodAst,
    source_names: SourceClassNames<'_>,
    budget: &mut Budget,
) -> Result<Option<crate::class_unit::FoldedRecordCustomConstructor>, StopReason> {
    emit_custom_canonical_record_constructor_inner(proved, ast, source_names, true, budget)
}

fn emit_custom_canonical_record_constructor_inner(
    proved: &ProvedRecord,
    ast: &crate::report::ClassSourceMethodAst,
    source_names: SourceClassNames<'_>,
    collect_segments: bool,
    budget: &mut Budget,
) -> Result<Option<crate::class_unit::FoldedRecordCustomConstructor>, StopReason> {
    use crate::ast::{ConstructorTarget, Expr, ExprKind, LambdaBody, Stmt, StmtKind};
    use std::collections::{BTreeMap, BTreeSet};

    let source = &ast.projection;
    if source.parameter_names.len() != proved.components.len() {
        return Ok(None);
    }
    let mut rename_map = BTreeMap::new();
    let mut old_param_names = BTreeSet::new();
    let mut target_names = BTreeSet::new();
    for (old_name, component) in source.parameter_names.iter().zip(&proved.components) {
        let Some(old_name) = old_name.as_deref() else {
            return Ok(None);
        };
        if !old_param_names.insert(old_name.to_owned())
            || !target_names.insert(component.name.clone())
        {
            return Ok(None);
        }
        if old_name != component.name {
            rename_map.insert(old_name.to_owned(), component.name.clone());
        }
    }

    let mut stmts = source.program.stmts.clone();
    let Some(first) = stmts.first() else {
        return Ok(None);
    };
    if !matches!(
        &first.kind,
        StmtKind::ConstructorCall {
            target: ConstructorTarget::Super,
            args
        } if args.is_empty()
    ) {
        return Ok(None);
    }
    stmts.remove(0);

    // Verify no non-parameter local declaration/binding collides with any renamed component name.
    fn has_collision(
        stmts: &[Stmt],
        old_params: &BTreeSet<String>,
        targets: &BTreeSet<String>,
    ) -> bool {
        fn expr_collides(
            expr: &Expr,
            old_params: &BTreeSet<String>,
            targets: &BTreeSet<String>,
        ) -> bool {
            match &expr.kind {
                ExprKind::Local(name) => targets.contains(name) && !old_params.contains(name),
                ExprKind::LocalAssign { name, value, .. } => {
                    (targets.contains(name) && !old_params.contains(name))
                        || expr_collides(value, old_params, targets)
                }
                ExprKind::ArrayAssign { target, value, .. } => {
                    expr_collides(target, old_params, targets)
                        || expr_collides(value, old_params, targets)
                }
                ExprKind::InstanceOf { value, binding, .. } => {
                    binding.as_ref().is_some_and(|b| targets.contains(b))
                        || expr_collides(value, old_params, targets)
                }
                ExprKind::Call { receiver, args, .. } => {
                    receiver
                        .as_deref()
                        .is_some_and(|r| expr_collides(r, old_params, targets))
                        || args.iter().any(|a| expr_collides(a, old_params, targets))
                }
                ExprKind::New {
                    qualifier, args, ..
                } => {
                    qualifier
                        .as_deref()
                        .is_some_and(|q| expr_collides(q, old_params, targets))
                        || args.iter().any(|a| expr_collides(a, old_params, targets))
                }
                ExprKind::Lambda { params, body } => {
                    params.iter().any(|p| targets.contains(&p.name))
                        || match body {
                            LambdaBody::Expression(e) => expr_collides(e, old_params, targets),
                            LambdaBody::Block(b) => has_collision(b, old_params, targets),
                        }
                }
                ExprKind::MethodReference { qualifier, .. } => {
                    expr_collides(qualifier, old_params, targets)
                }
                ExprKind::Field { receiver, .. } => expr_collides(receiver, old_params, targets),
                ExprKind::Index { array, index } => {
                    expr_collides(array, old_params, targets)
                        || expr_collides(index, old_params, targets)
                }
                ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
                    expr_collides(target, old_params, targets)
                }
                ExprKind::ArrayLength { array } => expr_collides(array, old_params, targets),
                ExprKind::NewArray {
                    lengths,
                    initializers,
                    ..
                } => {
                    lengths
                        .iter()
                        .any(|l| expr_collides(l, old_params, targets))
                        || initializers.as_ref().is_some_and(|inits| {
                            inits.iter().any(|i| expr_collides(i, old_params, targets))
                        })
                }
                ExprKind::Binary { left, right, .. } => {
                    expr_collides(left, old_params, targets)
                        || expr_collides(right, old_params, targets)
                }
                ExprKind::Conditional {
                    test,
                    when_true,
                    when_false,
                } => {
                    expr_collides(test, old_params, targets)
                        || expr_collides(when_true, old_params, targets)
                        || expr_collides(when_false, old_params, targets)
                }
                ExprKind::Concat { parts } => parts
                    .iter()
                    .any(|p| expr_collides(&p.value, old_params, targets)),
                ExprKind::Cast { value, .. }
                | ExprKind::Not { value }
                | ExprKind::Neg { value } => expr_collides(value, old_params, targets),
                ExprKind::IntegerSwitch {
                    selector,
                    arms,
                    default,
                } => {
                    expr_collides(selector, old_params, targets)
                        || arms
                            .iter()
                            .any(|a| expr_collides(&a.value, old_params, targets))
                        || expr_collides(default, old_params, targets)
                }
                ExprKind::TypeSwitch {
                    selector,
                    arms,
                    default,
                } => {
                    expr_collides(selector, old_params, targets)
                        || arms.iter().any(|a| {
                            a.label.any_binding(|binding| targets.contains(binding))
                                || a.expressions()
                                    .any(|e| expr_collides(e, old_params, targets))
                        })
                        || default
                            .as_deref()
                            .is_some_and(|d| expr_collides(d, old_params, targets))
                }
                ExprKind::Integer(_)
                | ExprKind::IntegerConstantName { .. }
                | ExprKind::Boolean(_)
                | ExprKind::Long(_)
                | ExprKind::Float(_)
                | ExprKind::Double(_)
                | ExprKind::Str(_)
                | ExprKind::Null
                | ExprKind::ClassLiteral { .. }
                | ExprKind::Path(_)
                | ExprKind::QualifiedThis { .. }
                | ExprKind::Super { .. } => false,
            }
        }
        for stmt in stmts {
            let collides = match &stmt.kind {
                StmtKind::Declare { name, value, .. } => {
                    targets.contains(name)
                        || value
                            .as_ref()
                            .is_some_and(|v| expr_collides(v, old_params, targets))
                }
                StmtKind::Assign { name, value } => {
                    (targets.contains(name) && !old_params.contains(name))
                        || expr_collides(value, old_params, targets)
                }
                StmtKind::Expr(e) | StmtKind::Throw { value: e } => {
                    expr_collides(e, old_params, targets)
                }
                StmtKind::FieldAssign {
                    receiver, value, ..
                } => {
                    receiver
                        .as_ref()
                        .is_some_and(|r| expr_collides(r, old_params, targets))
                        || expr_collides(value, old_params, targets)
                }
                StmtKind::IndexAssign {
                    array,
                    index,
                    value,
                    ..
                } => {
                    expr_collides(array, old_params, targets)
                        || expr_collides(index, old_params, targets)
                        || expr_collides(value, old_params, targets)
                }
                StmtKind::ConstructorCall { args, .. } => {
                    args.iter().any(|a| expr_collides(a, old_params, targets))
                }
                StmtKind::Return { value } => value
                    .as_ref()
                    .is_some_and(|v| expr_collides(v, old_params, targets)),
                StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {
                    false
                }
                StmtKind::Assert { cond, message } => {
                    expr_collides(cond, old_params, targets)
                        || message
                            .as_ref()
                            .is_some_and(|m| expr_collides(m, old_params, targets))
                }
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    expr_collides(cond, old_params, targets)
                        || has_collision(then_body, old_params, targets)
                        || has_collision(else_body, old_params, targets)
                }
                StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
                    expr_collides(cond, old_params, targets)
                        || has_collision(body, old_params, targets)
                }
                StmtKind::For {
                    init,
                    cond,
                    update,
                    body,
                    ..
                } => {
                    has_collision(std::slice::from_ref(init), old_params, targets)
                        || expr_collides(cond, old_params, targets)
                        || has_collision(std::slice::from_ref(update), old_params, targets)
                        || has_collision(body, old_params, targets)
                }
                StmtKind::ForEach {
                    name,
                    iterable,
                    body,
                    ..
                } => {
                    targets.contains(name)
                        || expr_collides(iterable, old_params, targets)
                        || has_collision(body, old_params, targets)
                }
                StmtKind::Switch { value, arms } => {
                    expr_collides(value, old_params, targets)
                        || arms
                            .iter()
                            .any(|a| has_collision(&a.body, old_params, targets))
                }
                StmtKind::Try {
                    resources,
                    catches,
                    body,
                    finally_body,
                } => {
                    resources.iter().any(|r| {
                        targets.contains(&r.name) || expr_collides(&r.value, old_params, targets)
                    }) || catches.iter().any(|c| {
                        targets.contains(&c.name) || has_collision(&c.body, old_params, targets)
                    }) || has_collision(body, old_params, targets)
                        || finally_body
                            .as_ref()
                            .is_some_and(|f| has_collision(f, old_params, targets))
                }
                StmtKind::Synchronized { lock, body } => {
                    expr_collides(lock, old_params, targets)
                        || has_collision(body, old_params, targets)
                }
            };
            if collides {
                return true;
            }
        }
        false
    }

    fn rename_expr(expr: &mut Expr, map: &BTreeMap<String, String>) {
        match &mut expr.kind {
            ExprKind::Local(name) => {
                if let Some(new_name) = map.get(name) {
                    *name = new_name.clone();
                }
            }
            ExprKind::LocalAssign { name, value, .. } => {
                if let Some(new_name) = map.get(name) {
                    *name = new_name.clone();
                }
                rename_expr(value, map);
            }
            ExprKind::ArrayAssign { target, value, .. } => {
                rename_expr(target, map);
                rename_expr(value, map);
            }
            ExprKind::InstanceOf { value, .. }
            | ExprKind::Cast { value, .. }
            | ExprKind::Not { value }
            | ExprKind::Neg { value } => rename_expr(value, map),
            ExprKind::Call { receiver, args, .. } => {
                if let Some(r) = receiver.as_deref_mut() {
                    rename_expr(r, map);
                }
                for a in args {
                    rename_expr(a, map);
                }
            }
            ExprKind::New {
                qualifier, args, ..
            } => {
                if let Some(q) = qualifier.as_deref_mut() {
                    rename_expr(q, map);
                }
                for a in args {
                    rename_expr(a, map);
                }
            }
            ExprKind::Lambda { body, .. } => match body {
                LambdaBody::Expression(e) => rename_expr(e, map),
                LambdaBody::Block(b) => rename_stmts(b, map),
            },
            ExprKind::MethodReference { qualifier, .. } => rename_expr(qualifier, map),
            ExprKind::Field { receiver, .. } => rename_expr(receiver, map),
            ExprKind::Index { array, index } => {
                rename_expr(array, map);
                rename_expr(index, map);
            }
            ExprKind::PostfixUpdate { target, .. } | ExprKind::PrefixUpdate { target, .. } => {
                rename_expr(target, map);
            }
            ExprKind::ArrayLength { array } => rename_expr(array, map),
            ExprKind::NewArray {
                lengths,
                initializers,
                ..
            } => {
                for l in lengths {
                    rename_expr(l, map);
                }
                if let Some(inits) = initializers {
                    for i in inits {
                        rename_expr(i, map);
                    }
                }
            }
            ExprKind::Binary { left, right, .. } => {
                rename_expr(left, map);
                rename_expr(right, map);
            }
            ExprKind::Conditional {
                test,
                when_true,
                when_false,
            } => {
                rename_expr(test, map);
                rename_expr(when_true, map);
                rename_expr(when_false, map);
            }
            ExprKind::Concat { parts } => {
                for p in parts {
                    rename_expr(&mut p.value, map);
                }
            }
            ExprKind::IntegerSwitch {
                selector,
                arms,
                default,
            } => {
                rename_expr(selector, map);
                for a in arms {
                    rename_expr(&mut a.value, map);
                }
                rename_expr(default, map);
            }
            ExprKind::TypeSwitch {
                selector,
                arms,
                default,
            } => {
                rename_expr(selector, map);
                for a in arms {
                    for e in a.expressions_mut() {
                        rename_expr(e, map);
                    }
                }
                if let Some(default) = default {
                    rename_expr(default, map);
                }
            }
            ExprKind::Integer(_)
            | ExprKind::IntegerConstantName { .. }
            | ExprKind::Boolean(_)
            | ExprKind::Long(_)
            | ExprKind::Float(_)
            | ExprKind::Double(_)
            | ExprKind::Str(_)
            | ExprKind::Null
            | ExprKind::ClassLiteral { .. }
            | ExprKind::Path(_)
            | ExprKind::QualifiedThis { .. }
            | ExprKind::Super { .. } => {}
        }
    }

    fn rename_stmts(stmts: &mut [Stmt], map: &BTreeMap<String, String>) {
        for stmt in stmts {
            match &mut stmt.kind {
                StmtKind::Declare { value, .. } => {
                    if let Some(v) = value {
                        rename_expr(v, map);
                    }
                }
                StmtKind::Assign { name, value } => {
                    if let Some(new_name) = map.get(name) {
                        *name = new_name.clone();
                    }
                    rename_expr(value, map);
                }
                StmtKind::Expr(e) | StmtKind::Throw { value: e } => rename_expr(e, map),
                StmtKind::FieldAssign {
                    receiver, value, ..
                } => {
                    if let Some(r) = receiver {
                        rename_expr(r, map);
                    }
                    rename_expr(value, map);
                }
                StmtKind::IndexAssign {
                    array,
                    index,
                    value,
                    ..
                } => {
                    rename_expr(array, map);
                    rename_expr(index, map);
                    rename_expr(value, map);
                }
                StmtKind::ConstructorCall { args, .. } => {
                    for a in args {
                        rename_expr(a, map);
                    }
                }
                StmtKind::Return { value } => {
                    if let Some(v) = value {
                        rename_expr(v, map);
                    }
                }
                StmtKind::Break { .. } | StmtKind::Continue { .. } | StmtKind::Fallback { .. } => {}
                StmtKind::Assert { cond, message } => {
                    rename_expr(cond, map);
                    if let Some(m) = message {
                        rename_expr(m, map);
                    }
                }
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    rename_expr(cond, map);
                    rename_stmts(then_body, map);
                    rename_stmts(else_body, map);
                }
                StmtKind::While { cond, body, .. } | StmtKind::DoWhile { cond, body, .. } => {
                    rename_expr(cond, map);
                    rename_stmts(body, map);
                }
                StmtKind::For {
                    init,
                    cond,
                    update,
                    body,
                    ..
                } => {
                    rename_stmts(std::slice::from_mut(init), map);
                    rename_expr(cond, map);
                    rename_stmts(std::slice::from_mut(update), map);
                    rename_stmts(body, map);
                }
                StmtKind::ForEach { iterable, body, .. } => {
                    rename_expr(iterable, map);
                    rename_stmts(body, map);
                }
                StmtKind::Switch { value, arms } => {
                    rename_expr(value, map);
                    for a in arms {
                        rename_stmts(&mut a.body, map);
                    }
                }
                StmtKind::Try {
                    resources,
                    catches,
                    body,
                    finally_body,
                } => {
                    for r in resources {
                        rename_expr(&mut r.value, map);
                    }
                    for c in catches {
                        rename_stmts(&mut c.body, map);
                    }
                    rename_stmts(body, map);
                    if let Some(f) = finally_body {
                        rename_stmts(f, map);
                    }
                }
                StmtKind::Synchronized { lock, body } => {
                    rename_expr(lock, map);
                    rename_stmts(body, map);
                }
            }
        }
    }

    if !rename_map.is_empty() {
        if has_collision(&stmts, &old_param_names, &target_names) {
            return Ok(None);
        }
        rename_stmts(&mut stmts, &rename_map);
    }

    let RecordCanonicalConstructor::Custom { index, visibility } = proved.canonical_constructor
    else {
        return Ok(None);
    };
    let body = crate::emit::emit_class_enum_constructor_statements(
        &stmts,
        &source.member,
        source_names,
        budget,
    )?;
    let body_segments = if collect_segments {
        let map = crate::emit::replay_class_source_statement_segments(
            &stmts,
            &source.member,
            source_names,
            2,
            &body,
            budget,
        )?;
        map.segments()
            .iter()
            .map(|segment| {
                (
                    segment.start() as u64,
                    segment.end() as u64,
                    segment.origin().bcis().into_iter().collect(),
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut params = String::new();
    for (idx, component) in proved.components.iter().enumerate() {
        if idx > 0 {
            params.push_str(", ");
        }
        params.push_str(component.ty.spell());
        params.push(' ');
        params.push_str(&component.name);
    }
    let visibility_prefix = match visibility {
        RecordConstructorVisibility::Public => "public ",
        RecordConstructorVisibility::Protected => "protected ",
        RecordConstructorVisibility::PackagePrivate => "",
        RecordConstructorVisibility::Private => "private ",
    };
    let header = format!(
        "    {visibility_prefix}{}({params}) {{\n",
        proved.simple_name
    );
    let body_start = header.len();
    let body_end = body_start + body.len();
    let text = format!("{header}{body}    }}\n");
    Ok(Some(crate::class_unit::FoldedRecordCustomConstructor {
        index,
        text,
        body_start,
        body_end,
        body_segments,
    }))
}

/// A reader error is a stop when it is the budget's or the cancellation's; any other failure is
/// the structural refusal `refusal` names.
fn reader_stop<T>(
    budget: &Budget,
    error: jarde_reader::error::Error,
    refusal: impl FnOnce() -> Result<T, StopReason>,
) -> Result<T, StopReason> {
    match error {
        error @ (jarde_reader::error::Error::Cancelled { .. }
        | jarde_reader::error::Error::BudgetExceeded { .. }) => {
            Err(stop_from_error(budget, error, None))
        }
        _ => refusal(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::budget::Limits;
    use jarde_reader::classfile::{class_facts, method_code_facts};
    use jarde_reader::model::{ByteSpan, JvmString};

    const COUNTER_BYTES: &[u8] =
        include_bytes!("../../../tests/fixtures/java17-records/Counter.class");
    const TICK_BYTES: &[u8] = include_bytes!("../../../tests/fixtures/java17-records/Tick.class");
    const ACC_VARARGS: u16 = 0x0080;
    const ACC_SYNTHETIC: u16 = 0x1000;

    fn test_budget() -> Budget {
        Budget::new(Limits {
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            ir_items: 1 << 20,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    fn load_ctor(
        bytes: &[u8],
    ) -> (
        JvmBytes,
        Vec<RecordComponentFacts>,
        MemberHeader,
        MethodCodeFacts,
        Vec<CpEntryFacts>,
    ) {
        let mut budget = test_budget();
        let class = class_facts(bytes, &mut budget).expect("class_facts");
        let modern = modern_facts(bytes, &class, OutputLevel::Java8, &mut budget).expect("modern");
        let components = modern.record.expect("record").components;
        let ctor = class
            .methods
            .iter()
            .find(|m| m.name.raw().0 == b"<init>")
            .expect("<init>")
            .clone();
        let code = method_code_facts(bytes, &ctor, &mut budget).expect("code");
        let owner = JvmBytes(class.this_class.raw().0.clone());
        (owner, components, ctor, code, class.constant_pool)
    }

    fn synthetic_exceptions_shell() -> AttributeShell {
        AttributeShell {
            name: JvmString::from_unicode("Exceptions"),
            span: ByteSpan {
                start: 0,
                length: 8,
            },
            content_span: ByteSpan {
                start: 6,
                length: 2,
            },
        }
    }

    #[test]
    fn component_descriptors_map_to_their_jvm_load_and_return_families() {
        assert_eq!(component_load(b"I"), Some((&OP_ILOAD[..], 1)));
        assert_eq!(component_load(b"Z"), Some((&OP_ILOAD[..], 1)));
        assert_eq!(component_load(b"J"), Some((&OP_LLOAD[..], 2)));
        assert_eq!(component_load(b"F"), Some((&OP_FLOAD[..], 1)));
        assert_eq!(component_load(b"D"), Some((&OP_DLOAD[..], 2)));
        assert_eq!(
            component_load(b"Ljava/lang/String;"),
            Some((&OP_ALOAD[..], 1))
        );
        assert_eq!(component_load(b"[I"), Some((&OP_ALOAD[..], 1)));
        assert_eq!(component_load(b"V"), None);
        assert_eq!(component_return(b"I"), Some(OP_IRETURN));
        assert_eq!(component_return(b"Z"), Some(OP_IRETURN));
        assert_eq!(component_return(b"J"), Some(OP_LRETURN));
        assert_eq!(component_return(b"F"), Some(OP_FRETURN));
        assert_eq!(component_return(b"D"), Some(OP_DRETURN));
        assert_eq!(component_return(b"Ljava/lang/String;"), Some(OP_ARETURN));
        assert_eq!(component_return(b"V"), None);
    }

    #[test]
    fn canonical_constructor_enforces_exact_visibility_flags_and_rejects_exceptions() {
        let (owner, components, ctor, code, pool) = load_ctor(COUNTER_BYTES);

        // Public record + public ctor -> proved as Generated.
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                ACC_PUBLIC,
                &components,
                &ctor,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(true)
        );
        // Package-private record + public ctor -> MUST NOT be omitted (wider visibility!).
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                0,
                &components,
                &ctor,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(false)
        );
        // Package-private record + package-private ctor -> proved as Generated.
        let mut pkg_ctor = ctor.clone();
        pkg_ctor.access_flags = 0;
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                0,
                &components,
                &pkg_ctor,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(true)
        );
        // Protected record + protected ctor -> proved as Generated; wider public ctor -> NOT omitted.
        let mut prot_ctor = ctor.clone();
        prot_ctor.access_flags = ACC_PROTECTED;
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                ACC_PROTECTED,
                &components,
                &prot_ctor,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(true)
        );
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                ACC_PROTECTED,
                &components,
                &ctor,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(false)
        );
        // Private record + private ctor -> proved as Generated; wider public/protected/pkg -> NOT omitted.
        let mut priv_ctor = ctor.clone();
        priv_ctor.access_flags = ACC_PRIVATE;
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                ACC_PRIVATE,
                &components,
                &priv_ctor,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(true)
        );
        for wider in [ACC_PUBLIC, ACC_PROTECTED, 0] {
            let mut mutated = ctor.clone();
            mutated.access_flags = wider;
            assert_eq!(
                prove_canonical_constructor(
                    &owner,
                    ACC_PRIVATE,
                    &components,
                    &mutated,
                    &code,
                    &pool,
                    &mut test_budget(),
                ),
                Ok(false),
                "private record with wider ctor flags=0x{wider:04x} must not be omitted"
            );
        }
        // Extra flag bits (ACC_VARARGS, ACC_SYNTHETIC, ACC_PROTECTED) -> rejected.
        for bad_flags in [
            ACC_PUBLIC | ACC_VARARGS,
            ACC_PUBLIC | ACC_SYNTHETIC,
            ACC_PROTECTED,
            ACC_PRIVATE,
        ] {
            let mut mutated = ctor.clone();
            mutated.access_flags = bad_flags;
            assert_eq!(
                prove_canonical_constructor(
                    &owner,
                    ACC_PUBLIC,
                    &components,
                    &mutated,
                    &code,
                    &pool,
                    &mut test_budget(),
                ),
                Ok(false),
                "flags=0x{bad_flags:04x} must be refused"
            );
        }
        // Exceptions attribute on canonical constructor -> rejected.
        let mut with_exc = ctor.clone();
        with_exc.attributes.push(synthetic_exceptions_shell());
        assert_eq!(
            prove_canonical_constructor(
                &owner,
                ACC_PUBLIC,
                &components,
                &with_exc,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(false)
        );
    }

    #[test]
    fn custom_canonical_constructor_visibility_matrix_and_exceptions_gate() {
        let (_owner, components, ctor, code, pool) = load_ctor(TICK_BYTES);

        // Public record: only ACC_PUBLIC is legal.
        for (flags, expected) in [
            (ACC_PUBLIC, Some(RecordConstructorVisibility::Public)),
            (ACC_PROTECTED, None),
            (0, None),
            (ACC_PRIVATE, None),
            (ACC_PUBLIC | ACC_VARARGS, None),
            (ACC_PUBLIC | ACC_SYNTHETIC, None),
        ] {
            let mut m = ctor.clone();
            m.access_flags = flags;
            assert_eq!(
                prove_custom_canonical_constructor_prefix(
                    ACC_PUBLIC,
                    &components,
                    &m,
                    &code,
                    &pool,
                    &mut test_budget(),
                ),
                Ok(expected),
                "public record with ctor flags 0x{flags:04x}"
            );
        }

        // Protected nested record: public and protected are legal; package-private and private rejected.
        for (flags, expected) in [
            (ACC_PUBLIC, Some(RecordConstructorVisibility::Public)),
            (ACC_PROTECTED, Some(RecordConstructorVisibility::Protected)),
            (0, None),
            (ACC_PRIVATE, None),
            (ACC_PROTECTED | ACC_VARARGS, None),
            (ACC_PROTECTED | ACC_SYNTHETIC, None),
        ] {
            let mut m = ctor.clone();
            m.access_flags = flags;
            assert_eq!(
                prove_custom_canonical_constructor_prefix(
                    ACC_PROTECTED,
                    &components,
                    &m,
                    &code,
                    &pool,
                    &mut test_budget(),
                ),
                Ok(expected),
                "protected record with ctor flags 0x{flags:04x}"
            );
        }

        // Package-private record: public, protected, and package-private are legal; private/varargs/synthetic rejected.
        for (flags, expected) in [
            (ACC_PUBLIC, Some(RecordConstructorVisibility::Public)),
            (ACC_PROTECTED, Some(RecordConstructorVisibility::Protected)),
            (0, Some(RecordConstructorVisibility::PackagePrivate)),
            (ACC_PRIVATE, None),
            (ACC_VARARGS, None),
            (ACC_PUBLIC | ACC_VARARGS, None),
            (ACC_SYNTHETIC, None),
        ] {
            let mut m = ctor.clone();
            m.access_flags = flags;
            assert_eq!(
                prove_custom_canonical_constructor_prefix(
                    0,
                    &components,
                    &m,
                    &code,
                    &pool,
                    &mut test_budget(),
                ),
                Ok(expected),
                "package-private record with ctor flags 0x{flags:04x}"
            );
        }

        // Private nested record: all 4 JLS §8.10.4.1 visibility levels are legal; extra bits rejected.
        for (flags, expected) in [
            (ACC_PUBLIC, Some(RecordConstructorVisibility::Public)),
            (ACC_PROTECTED, Some(RecordConstructorVisibility::Protected)),
            (0, Some(RecordConstructorVisibility::PackagePrivate)),
            (ACC_PRIVATE, Some(RecordConstructorVisibility::Private)),
            (ACC_PRIVATE | ACC_VARARGS, None),
            (ACC_PRIVATE | ACC_SYNTHETIC, None),
            (ACC_PUBLIC | ACC_PRIVATE, None),
        ] {
            let mut m = ctor.clone();
            m.access_flags = flags;
            assert_eq!(
                prove_custom_canonical_constructor_prefix(
                    ACC_PRIVATE,
                    &components,
                    &m,
                    &code,
                    &pool,
                    &mut test_budget(),
                ),
                Ok(expected),
                "private record with ctor flags 0x{flags:04x}"
            );
        }

        // Exceptions attribute on custom canonical constructor -> refused.
        let mut with_exc = ctor.clone();
        with_exc.attributes.push(synthetic_exceptions_shell());
        assert_eq!(
            prove_custom_canonical_constructor_prefix(
                ACC_PUBLIC,
                &components,
                &with_exc,
                &code,
                &pool,
                &mut test_budget(),
            ),
            Ok(None)
        );
    }
}
